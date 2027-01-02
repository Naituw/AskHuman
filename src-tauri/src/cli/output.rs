//! 结果区块格式化（区块结构固定，字段标记恒英文、不本地化）。
//!
//! 字段标记（`[selected_options]` 等）为固定英文常量（D6），与 `--agent-help`/`--scripting-help`
//! 共用同一常量，保证「AI 看到的实际输出」与 help 文档一致；仅**值文案**（取消/未作答/确认继续）
//! 仍随界面语言本地化。结构（分组顺序/`# Qn`/`---`）不随语言变化。

use crate::annotations::{self, AttachmentAnnotationGroup, UserAnnotation};
use crate::i18n::{tr, Lang};
use crate::models::{AskRequest, ChannelAction, ChannelResult, Interjection};
use serde::Serialize;

/// 字段标记（恒英文，不本地化）。图片与文件已合并为单一 `[files]`（D6b）。
pub const MARKER_SELECTED_OPTIONS: &str = "[selected_options]";
pub const MARKER_USER_INPUT: &str = "[user_input]";
pub const MARKER_FILES: &str = "[files]";
pub const MARKER_STATUS: &str = "[status]";
/// The user's notes on passages of the message (spec `message-annotations`): a `> quote` line and
/// the note for each, a blank line between notes.
pub const MARKER_USER_ANNOTATIONS: &str = "[user_annotations]";
pub const MARKER_USER_INTERJECTION: &str = "[user_interjection]";

/// 剥掉待办选项的展示前缀「执行待办：」（`whatsNext.todoPrefix`），还原待办原文。
/// 构建端与渲染端可能语言不一致（理论上同进程同语言，但求稳）：两种语言的前缀都尝试。
pub fn strip_todo_prefix(text: &str) -> &str {
    for lang in [Lang::En, Lang::Zh] {
        let prefix = tr(lang, "whatsNext.todoPrefix");
        if let Some(rest) = text.strip_prefix(prefix) {
            return rest;
        }
    }
    text
}

/// 取消路径输出。
pub fn cancel_output(lang: Lang) -> String {
    format!("{}\n{}", MARKER_STATUS, tr(lang, "status.cancel"))
}

/// Text output of an automatic reply (away mode / mute): a status block like a cancellation, so
/// the Agent reads it as "no answer from the user, and this is what to do now".
pub fn auto_reply_output(text: &str) -> String {
    format!("{}\n{}", MARKER_STATUS, text)
}

/// JSON output of an automatic reply. `action` is `auto_reply` (never `answer` or `cancel`) and
/// `channel` names which automatic reply it was (`away` / `mute`).
pub fn auto_reply_json(channel: &str, text: &str) -> String {
    serde_json::to_string_pretty(&serde_json::json!({
        "action": "auto_reply",
        "channel": channel,
        "status": text,
    }))
    .unwrap_or_default()
}

/// Appends a status text to an already rendered answer: the guidance that comes with a one-shot
/// directive sent along with the answer. Text output gets a trailing `[status]` block; JSON output
/// gets its `status` field filled in (an existing status stays, the new text follows it) and, when
/// `directive` names the kind, a `directive` field so a reader can tell the status is guidance
/// that came with a real answer.
pub fn append_status(stdout: &str, text: &str, json: bool, directive: Option<&str>) -> String {
    if json {
        return match serde_json::from_str::<serde_json::Value>(stdout) {
            Ok(serde_json::Value::Object(mut map)) => {
                let merged = match map.get("status").and_then(serde_json::Value::as_str) {
                    Some(existing) if !existing.trim().is_empty() => format!("{existing}\n{text}"),
                    _ => text.to_string(),
                };
                map.insert("status".into(), serde_json::Value::String(merged));
                if let Some(kind) = directive {
                    map.insert("directive".into(), serde_json::Value::String(kind.into()));
                }
                serde_json::to_string_pretty(&serde_json::Value::Object(map))
                    .unwrap_or_else(|_| stdout.to_string())
            }
            // Not an object or not JSON at all: never produce broken JSON.
            _ => stdout.to_string(),
        };
    }
    let body = stdout.trim_end();
    if body.is_empty() {
        auto_reply_output(text)
    } else {
        format!("{body}\n\n{}\n{}", MARKER_STATUS, text)
    }
}

/// 单题的已渲染回答（图片已落盘为路径，文件为透传的绝对路径）。
pub struct RenderedAnswer<'a> {
    pub selected_options: &'a [String],
    pub user_input: Option<&'a str>,
    pub image_paths: &'a [String],
    pub file_paths: &'a [String],
}

impl RenderedAnswer<'_> {
    /// 空回答：没选项、没（去空白后的）输入、没图片、没回复文件。
    fn is_empty(&self) -> bool {
        self.selected_options.is_empty()
            && self.user_input.map(|s| s.trim().is_empty()).unwrap_or(true)
            && self.image_paths.is_empty()
            && self.file_paths.is_empty()
    }

    fn body(&self, lang: Lang) -> String {
        send_output(
            lang,
            self.selected_options,
            self.user_input,
            self.image_paths,
            self.file_paths,
        )
    }
}

fn unanswered_output(lang: Lang) -> String {
    format!("{}\n{}", MARKER_STATUS, tr(lang, "status.unanswered"))
}

/// 按问题聚合「发送」路径的输出（取消路径请直接用 `cancel_output`）。
///
/// - 单题：现状格式（无 `# Q1` 头）；空回答 → 未作答状态。
/// - 多题：每题 `# Qn` + 区块，题间用 `---` 分隔；未答题为未作答状态；
///   全部未答 → 仅输出一次取消提示。
/// - 附注（spec message-annotations D7）：单题接在其余区块之后；多题放在最后一题之后，用 `---`
///   隔开、不带 `# Qn`；回答全空而有附注时只输出附注区块（既不是「未作答」，也不是「取消」）。
#[cfg(test)]
pub fn aggregate_output(
    lang: Lang,
    answers: &[RenderedAnswer],
    annotations: &[UserAnnotation],
    interjections: &[Interjection],
) -> String {
    aggregate_output_with_attachments(lang, answers, annotations, &[], interjections)
}

/// Aggregates the Send output including both message and attachment/image annotations.
pub fn aggregate_output_with_attachments(
    lang: Lang,
    answers: &[RenderedAnswer],
    annotations: &[UserAnnotation],
    attachment_annotations: &[AttachmentAnnotationGroup],
    interjections: &[Interjection],
) -> String {
    let extras = [
        annotations::render_combined_block(annotations, attachment_annotations),
        interjection_block(interjections),
    ]
    .into_iter()
    .filter(|section| !section.is_empty())
    .collect::<Vec<_>>()
    .join("\n\n");
    let nothing_answered = answers.iter().all(|a| a.is_empty());
    if !extras.is_empty() && nothing_answered {
        return extras;
    }

    if answers.len() <= 1 {
        let body = match answers.first() {
            Some(a) if !a.is_empty() => a.body(lang),
            _ => unanswered_output(lang),
        };
        return if extras.is_empty() {
            body
        } else {
            format!("{body}\n\n{extras}")
        };
    }

    if nothing_answered {
        return cancel_output(lang);
    }

    let mut parts: Vec<String> = answers
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let body = if a.is_empty() {
                unanswered_output(lang)
            } else {
                a.body(lang)
            };
            format!("# Q{}\n{}", i + 1, body)
        })
        .collect();
    if !extras.is_empty() {
        parts.push(extras);
    }
    parts.join("\n\n---\n\n")
}

pub(crate) fn interjection_block(interjections: &[Interjection]) -> String {
    interjections
        .iter()
        .map(|entry| {
            let mut block = MARKER_USER_INTERJECTION.to_string();
            if let Some(note_id) = &entry.note_id {
                block.push_str("\nin_reply_to: ");
                block.push_str(note_id);
            } else if let Some(quote) = &entry.in_reply_to {
                block.push_str("\n> ");
                block.push_str(quote);
            }
            if !entry.message.is_empty() {
                block.push('\n');
                block.push_str(&entry.message);
            }
            if !entry.annotations.is_empty() {
                block.push_str("\n\n");
                block.push_str(&crate::prompts::interjection_annotations(
                    &entry.annotations,
                ));
            }
            if !entry.attachments.is_empty() {
                block.push_str("\n\n");
                block.push_str(&crate::prompts::interjection_attachments(
                    &entry.attachments,
                ));
            }
            block
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// 成功路径输出（图片已落盘，传入路径列表；文件为用户拖入的非图片绝对路径，直接透传）。
pub fn send_output(
    lang: Lang,
    selected_options: &[String],
    user_input: Option<&str>,
    image_paths: &[String],
    file_paths: &[String],
) -> String {
    let mut sections: Vec<String> = Vec::new();

    if !selected_options.is_empty() {
        sections.push(format!(
            "{}\n{}",
            MARKER_SELECTED_OPTIONS,
            selected_options.join(", ")
        ));
    }

    if let Some(input) = user_input {
        let trimmed = input.trim();
        if !trimmed.is_empty() {
            sections.push(format!("{}\n{}", MARKER_USER_INPUT, trimmed));
        }
    }

    // 图片落盘路径 + 透传文件路径，合并为单一 `[files]`（D6b：模型按后缀区分类型）。
    let files: Vec<&String> = image_paths.iter().chain(file_paths.iter()).collect();
    if !files.is_empty() {
        let joined = files
            .iter()
            .map(|p| p.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!("{}\n{}", MARKER_FILES, joined));
    }

    if sections.is_empty() {
        sections.push(format!(
            "{}\n{}",
            MARKER_USER_INPUT,
            tr(lang, "status.confirmContinue")
        ));
    }

    sections.join("\n\n")
}

/// whats-next 提交的语义映射结果（spec todo-whats-next D2 表格五分支）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WhatsNextReply {
    /// Selected todo links with an optional supplement, or a typed task.
    Task(String),
    /// Caller-suggested next tasks selected by the human. Keep ordinary Ask semantics:
    /// the options stay under `[selected_options]` and an optional supplement stays under
    /// `[user_input]`.
    Suggested {
        options: Vec<String>,
        user_input: Option<String>,
    },
    /// Approve ending and hand off to a fresh session: carries the "Approve & Hand Off" option
    /// text to `[selected_options]`.
    HandOff(String),
    /// 准许结束：携带「结束本轮」选项原文 → `[selected_options]`（第 19 轮定案：复用
    /// Ask 标准区块，不再输出固定英文结束句；agent 据 rules 语义判断可结束）。
    End(String),
    /// Notes on the message sent with an empty submission or with the end option (spec
    /// `message-annotations` D5): the end is not approved, the Agent only gets the notes (and any
    /// files) to answer, then asks again.
    NotesOnly,
    /// Attachments sent without a task choice or free text (or together with the end option):
    /// like `NotesOnly`, the end is not approved and only `[files]` is delivered.
    FilesOnly,
    /// 未作答 / 取消：沿用普通 Ask 取消语义（`[status]` 指示继续询问）。
    Cancelled,
}

/// whats-next 提交映射（纯函数，spec todo-whats-next D2/D3）。
///
/// Todo choices become links to the tasks; caller suggestions preserve ordinary Ask option/input
/// blocks. The final end option approves ending only when no task, free text, note, or attachment
/// was submitted.
/// A selected todo stays pending until an agent claims and completes it.
///
/// Notes or attachments on a Send submission override an end approval or empty submission so the
/// turn is not ended or treated as cancelled — having something to share means the turn is not done.
pub fn whats_next_reply(
    lang: Lang,
    request: &AskRequest,
    result: &ChannelResult,
) -> WhatsNextReply {
    let reply = whats_next_task_or_end(lang, request, result);
    let has_notes = result.action == ChannelAction::Send
        && (!result.annotations.is_empty()
            || !result.attachment_annotations.is_empty()
            || !result.interjections.is_empty());
    let has_attachments = result.action == ChannelAction::Send
        && result
            .answers
            .iter()
            .any(|answer| !answer.images.is_empty() || !answer.files.is_empty());
    match reply {
        WhatsNextReply::HandOff(_) | WhatsNextReply::End(_) | WhatsNextReply::Cancelled
            if has_notes =>
        {
            WhatsNextReply::NotesOnly
        }
        WhatsNextReply::HandOff(_) | WhatsNextReply::End(_) | WhatsNextReply::Cancelled
            if has_attachments =>
        {
            WhatsNextReply::FilesOnly
        }
        other => other,
    }
}

/// The submission mapping without notes: task, suggestion, end approval or cancellation.
fn whats_next_task_or_end(
    lang: Lang,
    request: &AskRequest,
    result: &ChannelResult,
) -> WhatsNextReply {
    if result.action == ChannelAction::Cancel {
        return WhatsNextReply::Cancelled;
    }
    let answer = result.answers.first();
    let input = answer
        .and_then(|a| a.user_input.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let options = request
        .questions
        .first()
        .map(|q| q.predefined_options.as_slice())
        .unwrap_or(&[]);
    let selected = answer.map(|a| a.selected_options.as_slice()).unwrap_or(&[]);
    // Snapshot channels return the displayed option. Live queues already sent their links as input.
    let task_text = options
        .iter()
        .filter(|option| selected.contains(&option.text))
        .filter_map(|todo| {
            let id = todo.todo_id.as_deref()?;
            let text = todo
                .todo_text
                .as_deref()
                .unwrap_or_else(|| strip_todo_prefix(&todo.text));
            Some(crate::todo_refs::assignment(lang, text, id))
        })
        .chain(input.map(str::to_owned))
        .collect::<Vec<_>>()
        .join("\n\n");
    let end_index = options.len().saturating_sub(1);
    let suggestions: Vec<String> = options
        .iter()
        .take(end_index)
        .filter(|option| {
            option.todo_id.is_none() && !option.handoff && selected.contains(&option.text)
        })
        .map(|option| option.text.clone())
        .collect();
    if !suggestions.is_empty() {
        return WhatsNextReply::Suggested {
            options: suggestions,
            user_input: Some(task_text).filter(|text| !text.is_empty()),
        };
    }
    if !task_text.is_empty() {
        return WhatsNextReply::Task(task_text);
    }
    if request.whats_next_handoff.is_some() {
        if let Some(handoff_option) = options
            .iter()
            .find(|option| option.handoff && selected.contains(&option.text))
        {
            return WhatsNextReply::HandOff(handoff_option.text.clone());
        }
    }
    let selected_end = options
        .last()
        .filter(|option| !option.handoff && selected.contains(&option.text))
        .map(|option| option.text.clone());
    match selected_end {
        Some(end_text) => WhatsNextReply::End(end_text),
        None => WhatsNextReply::Cancelled,
    }
}

/// whats-next 的 stdout 渲染（spec D3，第 19 轮定案：复用 Ask 标准区块）。
/// 派活 → `[user_input]` + 任务文本；准许结束 → `[selected_options]` + 结束选项原文；
/// 取消沿用 `[status]`（从不带附注）。回答附带的图片/文件已由调用方落盘为路径，非空时按既有
/// `[files]` 区块附后（普通 Ask 同一契约）。附注（spec message-annotations D5）在 `[files]` 之后，
/// `NotesOnly` 只有 `[files]`（如有）与附注区块，没有「结束本轮」那行。
///
/// The app renders through `whats_next_output_with_attachments`; this shorter form is what the
/// unit tests use (its only other caller, the auto-run todo takeover, was retired).
#[cfg(test)]
pub fn whats_next_output(
    reply: &WhatsNextReply,
    file_paths: &[String],
    annotations: &[UserAnnotation],
    interjections: &[Interjection],
    lang: Lang,
) -> String {
    whats_next_output_with_attachments(reply, file_paths, annotations, &[], interjections, lang)
}

/// Renders whats-next stdout including both message and attachment/image annotations.
pub fn whats_next_output_with_attachments(
    reply: &WhatsNextReply,
    file_paths: &[String],
    annotations: &[UserAnnotation],
    attachment_annotations: &[AttachmentAnnotationGroup],
    interjections: &[Interjection],
    lang: Lang,
) -> String {
    let base = match reply {
        WhatsNextReply::Task(text) => format!("{}\n{}", MARKER_USER_INPUT, text),
        WhatsNextReply::Suggested {
            options,
            user_input,
        } => send_output(lang, options, user_input.as_deref(), &[], &[]),
        WhatsNextReply::HandOff(text) | WhatsNextReply::End(text) => {
            format!("{}\n{}", MARKER_SELECTED_OPTIONS, text)
        }
        WhatsNextReply::NotesOnly | WhatsNextReply::FilesOnly => String::new(),
        WhatsNextReply::Cancelled => return cancel_output(lang),
    };
    let mut sections: Vec<String> = Vec::new();
    if !base.is_empty() {
        sections.push(base);
    }
    if !file_paths.is_empty() {
        sections.push(format!("{}\n{}", MARKER_FILES, file_paths.join("\n")));
    }
    let notes = annotations::render_combined_block(annotations, attachment_annotations);
    if !notes.is_empty() {
        sections.push(notes);
    }
    if !interjections.is_empty() {
        sections.push(interjection_block(interjections));
    }
    sections.join("\n\n")
}

/// Appends a `[status]` block to `whats_next` stdout (e.g. handoff launch confirmation or error).
pub fn append_whats_next_status(stdout: &str, status: &str) -> String {
    let block = format!("{}\n{}", MARKER_STATUS, status);
    if stdout.trim().is_empty() {
        block
    } else {
        format!("{stdout}\n\n{block}")
    }
}

/// 结构化 JSON 输出（D7）：snake_case、美化多行、省略空字段；`answers` 仅含**有作答**的题。
/// `image_paths_per_q` 为各题已落盘图片路径（与 `result.answers` 同序），与透传文件合并进 `files`。
pub fn render_json(
    request: &AskRequest,
    result: &ChannelResult,
    image_paths_per_q: &[Vec<String>],
    lang: Lang,
) -> String {
    render_json_with_attachments(
        request,
        result,
        image_paths_per_q,
        &result.attachment_annotations,
        lang,
    )
}

/// Structured JSON output with materialized attachment/image annotations.
pub fn render_json_with_attachments(
    request: &AskRequest,
    result: &ChannelResult,
    image_paths_per_q: &[Vec<String>],
    attachment_annotations: &[AttachmentAnnotationGroup],
    lang: Lang,
) -> String {
    #[derive(Serialize)]
    struct JsonOutput<'a> {
        action: &'static str,
        channel: String,
        /// 本次提问的状态说明（与文本侧 `[status]` 一致）：取消时是「必须重新确认」的引导，
        /// 重放旧回答时是重放说明（spec duplicate-ask-coalescing D7）。无特殊状态时省略。
        /// **判断是否被取消看 `action`**，不要用「有没有 status」来判断。
        #[serde(skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        answers: Vec<JsonAnswer>,
        /// The user's notes on passages of the message, quotes whole. Absent when there are none;
        /// notes alone make an `answer` without `answers`.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        user_annotations: Vec<UserAnnotation>,
        /// Materialized attachment and image annotations (spec `attachment-annotations` §5.3).
        #[serde(skip_serializing_if = "Vec::is_empty")]
        attachment_annotations: Vec<serde_json::Value>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        user_interjections: Vec<JsonInterjection<'a>>,
    }
    #[derive(Serialize)]
    struct JsonInterjection<'a> {
        in_reply_to: &'a str,
        message: &'a str,
        annotations: &'a [UserAnnotation],
        attachments: Vec<&'a str>,
    }
    #[derive(Serialize)]
    struct JsonAnswer {
        question_index: usize,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        selected_options: Vec<String>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        selected_indices: Vec<usize>,
        #[serde(skip_serializing_if = "Option::is_none")]
        user_input: Option<String>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        files: Vec<String>,
        /// The Stop hook uses these IDs to distinguish task links from typed input.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        todo_ids: Vec<String>,
    }

    let action = match result.action {
        ChannelAction::Send => "answer",
        ChannelAction::Cancel => "cancel",
    };

    let mut answers: Vec<JsonAnswer> = Vec::new();
    if matches!(result.action, ChannelAction::Send) {
        for (i, ans) in result.answers.iter().enumerate() {
            let user_input = ans
                .user_input
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            let images = image_paths_per_q.get(i).map(Vec::as_slice).unwrap_or(&[]);
            let files: Vec<String> = images.iter().chain(ans.files.iter()).cloned().collect();

            // 跳过空回答（与文本侧 is_empty 一致：无选项 / 无输入 / 无附件）。
            if ans.selected_options.is_empty() && user_input.is_none() && files.is_empty() {
                continue;
            }

            // 选项原文 → 0 基下标（推荐前缀不进 selected_options，按原文匹配；重复取首个）。
            let opts = request
                .questions
                .get(i)
                .map(|q| q.predefined_options.as_slice())
                .unwrap_or(&[]);
            let selected_indices: Vec<usize> = ans
                .selected_options
                .iter()
                .filter_map(|sel| opts.iter().position(|o| &o.text == sel))
                .collect();

            let todo_ids = if request.todo_queue {
                ans.todo_ids.clone()
            } else {
                Vec::new()
            };
            answers.push(JsonAnswer {
                question_index: i,
                selected_options: ans.selected_options.clone(),
                selected_indices,
                user_input,
                files,
                todo_ids,
            });
        }
    }

    // 取消路径补上引导文案（D：MCP / 脚本据此重新确认，不把取消当默认放行）。
    let status = match result.action {
        ChannelAction::Cancel => Some(tr(lang, "status.cancel").to_string()),
        ChannelAction::Send => None,
    };

    let user_annotations = match result.action {
        ChannelAction::Send => result.annotations.clone(),
        ChannelAction::Cancel => Vec::new(),
    };
    let attachment_annotations = match result.action {
        ChannelAction::Send => {
            annotations::render_json_attachment_annotations(attachment_annotations)
        }
        ChannelAction::Cancel => Vec::new(),
    };
    let user_interjections = if result.action == ChannelAction::Send {
        result
            .interjections
            .iter()
            .map(|entry| JsonInterjection {
                in_reply_to: entry
                    .note_id
                    .as_deref()
                    .or(entry.in_reply_to.as_deref())
                    .unwrap_or_default(),
                message: &entry.message,
                annotations: &entry.annotations,
                attachments: entry
                    .attachments
                    .iter()
                    .map(|file| file.path.as_str())
                    .collect(),
            })
            .collect()
    } else {
        Vec::new()
    };

    let out = JsonOutput {
        action,
        channel: result.source_channel_id.clone(),
        status,
        answers,
        user_annotations,
        attachment_annotations,
        user_interjections,
    };
    serde_json::to_string_pretty(&out).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|x| x.to_string()).collect()
    }

    // 结构断言用英文（源语言）；字段标记恒英文，不随语言变化。

    #[test]
    fn auto_reply_text_is_a_status_block() {
        assert_eq!(auto_reply_output("go on"), "[status]\ngo on");
    }

    #[test]
    fn auto_reply_json_has_its_own_action_and_never_looks_like_an_answer() {
        let value: serde_json::Value =
            serde_json::from_str(&auto_reply_json("away", "go on")).unwrap();
        assert_eq!(value["action"], "auto_reply");
        assert_eq!(value["channel"], "away");
        assert_eq!(value["status"], "go on");
        assert!(value.get("answers").is_none());
    }

    #[test]
    fn append_status_follows_a_text_answer_in_its_own_block() {
        let out = append_status("[selected_options]\nA\n", "stop asking", false, None);
        assert_eq!(out, "[selected_options]\nA\n\n[status]\nstop asking");
        // With no answer at all only the status remains.
        assert_eq!(
            append_status("", "stop asking", false, None),
            "[status]\nstop asking"
        );
    }

    #[test]
    fn append_status_fills_the_json_status_field_and_keeps_an_existing_one() {
        let out = append_status(
            r#"{"action":"answer","answers":[]}"#,
            "stop asking",
            true,
            Some("mute"),
        );
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["action"], "answer");
        assert_eq!(value["status"], "stop asking");
        assert_eq!(value["directive"], "mute");
        let out = append_status(
            r#"{"action":"answer","status":"replayed"}"#,
            "stop asking",
            true,
            None,
        );
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["status"], "replayed\nstop asking");
        assert!(value.get("directive").is_none());
        // Broken JSON is left alone rather than made worse.
        assert_eq!(append_status("not json", "x", true, None), "not json");
    }

    #[test]
    fn options_only() {
        let out = send_output(Lang::En, &s(&["A", "B"]), None, &[], &[]);
        assert_eq!(out, "[selected_options]\nA, B");
    }

    #[test]
    fn input_trimmed() {
        let out = send_output(Lang::En, &[], Some("  hi  \n"), &[], &[]);
        assert_eq!(out, "[user_input]\nhi");
    }

    #[test]
    fn empty_input_omitted() {
        let out = send_output(Lang::En, &[], Some("   "), &[], &[]);
        assert_eq!(out, "[user_input]\nUser confirmed to continue");
    }

    #[test]
    fn images_render_as_files() {
        let out = send_output(Lang::En, &s(&["A"]), Some("hi"), &s(&["/tmp/a.png"]), &[]);
        assert_eq!(
            out,
            "[selected_options]\nA\n\n[user_input]\nhi\n\n[files]\n/tmp/a.png"
        );
    }

    #[test]
    fn images_and_files_merge_into_single_files_block() {
        let out = send_output(
            Lang::En,
            &[],
            Some("hi"),
            &s(&["/tmp/a.png"]),
            &s(&["/tmp/b.md"]),
        );
        assert_eq!(out, "[user_input]\nhi\n\n[files]\n/tmp/a.png\n/tmp/b.md");
    }

    #[test]
    fn empty_all_confirms_continue() {
        let out = send_output(Lang::En, &[], None, &[], &[]);
        assert_eq!(out, "[user_input]\nUser confirmed to continue");
    }

    #[test]
    fn markers_not_localized_in_zh() {
        // 字段标记恒英文；仅值文案随语言（此例值是用户输入，原样保留）。
        let out = send_output(Lang::Zh, &s(&["A"]), Some("你好"), &[], &[]);
        assert_eq!(out, "[selected_options]\nA\n\n[user_input]\n你好");
    }

    #[test]
    fn cancel_text() {
        assert!(cancel_output(Lang::En).starts_with("[status]\n"));
        assert!(cancel_output(Lang::Zh).starts_with("[status]\n"));
    }

    fn ans<'a>(
        opts: &'a [String],
        input: Option<&'a str>,
        imgs: &'a [String],
        files: &'a [String],
    ) -> RenderedAnswer<'a> {
        RenderedAnswer {
            selected_options: opts,
            user_input: input,
            image_paths: imgs,
            file_paths: files,
        }
    }

    #[test]
    fn single_answered_keeps_current_format() {
        let opts = s(&["A"]);
        let out = aggregate_output(Lang::En, &[ans(&opts, Some("hi"), &[], &[])], &[], &[]);
        assert_eq!(out, "[selected_options]\nA\n\n[user_input]\nhi");
    }

    #[test]
    fn single_empty_is_unanswered() {
        let out = aggregate_output(Lang::En, &[ans(&[], Some("   "), &[], &[])], &[], &[]);
        assert_eq!(out, "[status]\nThe user did not answer this question");
    }

    #[test]
    fn multi_all_answered_grouped() {
        let o1 = s(&["A"]);
        let out = aggregate_output(
            Lang::En,
            &[ans(&o1, None, &[], &[]), ans(&[], Some("ok"), &[], &[])],
            &[],
            &[],
        );
        assert_eq!(
            out,
            "# Q1\n[selected_options]\nA\n\n---\n\n# Q2\n[user_input]\nok"
        );
    }

    #[test]
    fn multi_partial_unanswered() {
        let o1 = s(&["A"]);
        let out = aggregate_output(
            Lang::En,
            &[ans(&o1, None, &[], &[]), ans(&[], None, &[], &[])],
            &[],
            &[],
        );
        assert_eq!(
            out,
            "# Q1\n[selected_options]\nA\n\n---\n\n# Q2\n[status]\nThe user did not answer this question"
        );
    }

    #[test]
    fn multi_all_unanswered_is_cancel() {
        let out = aggregate_output(
            Lang::En,
            &[ans(&[], None, &[], &[]), ans(&[], Some(" "), &[], &[])],
            &[],
            &[],
        );
        assert_eq!(out, cancel_output(Lang::En));
    }

    // ===== render_json =====

    use crate::models::{MessagePrompt, OptionItem, OutputFormat, Question, QuestionAnswer};

    fn req(questions: Vec<Question>) -> AskRequest {
        let mut r = AskRequest::new(MessagePrompt::default(), questions, true);
        r.output_format = OutputFormat::Json;
        r
    }

    fn q(opts: &[&str]) -> Question {
        Question::new(
            "Q".into(),
            opts.iter().map(|t| OptionItem::new(*t, false)).collect(),
        )
    }

    fn answered(opts: &[&str], input: Option<&str>, files: &[&str]) -> QuestionAnswer {
        QuestionAnswer {
            selected_options: opts.iter().map(|x| x.to_string()).collect(),
            user_input: input.map(|s| s.to_string()),
            images: Vec::new(),
            files: files.iter().map(|x| x.to_string()).collect(),
            todo_ids: Vec::new(),
        }
    }

    #[test]
    fn json_answer_maps_indices_and_omits_empty_fields() {
        let request = req(vec![q(&["staging", "production"])]);
        let result = ChannelResult {
            action: ChannelAction::Send,
            answers: vec![answered(&["production"], None, &[])],
            source_channel_id: "popup".into(),
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            interjections: Vec::new(),
        };
        let json = render_json(&request, &result, &[vec![]], Lang::En);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["action"], "answer");
        assert_eq!(v["channel"], "popup");
        assert_eq!(v["answers"][0]["question_index"], 0);
        assert_eq!(v["answers"][0]["selected_options"][0], "production");
        assert_eq!(v["answers"][0]["selected_indices"][0], 1);
        // 未填字段应省略。
        assert!(v["answers"][0].get("user_input").is_none());
        assert!(v["answers"][0].get("files").is_none());
        // 正常作答不应出现 status。
        assert!(v.get("status").is_none());
    }

    #[test]
    fn json_skips_empty_answers_keeps_original_index() {
        let request = req(vec![q(&["A"]), q(&["B"]), q(&["C"])]);
        let result = ChannelResult {
            action: ChannelAction::Send,
            answers: vec![
                QuestionAnswer::default(),   // Q0 未答
                answered(&["B"], None, &[]), // Q1 已答
                QuestionAnswer::default(),   // Q2 未答
            ],
            source_channel_id: "slack".into(),
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            interjections: Vec::new(),
        };
        let v: serde_json::Value = serde_json::from_str(&render_json(
            &request,
            &result,
            &[vec![], vec![], vec![]],
            Lang::En,
        ))
        .unwrap();
        assert_eq!(v["answers"].as_array().unwrap().len(), 1);
        assert_eq!(v["answers"][0]["question_index"], 1);
    }

    #[test]
    fn json_names_the_picked_todos_only_for_a_live_todo_queue() {
        // A Stop confirmation of a project (`todo_queue`) lists the live queue; the Stop hook needs
        // to know which todos the answer carries (docs/specs/todo-list-actions.md D10).
        let mut live = req(vec![q(&["Continue", "End"])]);
        live.todo_queue = true;
        let mut picked = answered(&[], Some("Fix the flaky test"), &["/tmp/log.txt"]);
        picked.todo_ids = vec!["t1".into()];
        let result = ChannelResult {
            action: ChannelAction::Send,
            answers: vec![picked.clone()],
            source_channel_id: "popup".into(),
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            interjections: Vec::new(),
        };
        let v: serde_json::Value =
            serde_json::from_str(&render_json(&live, &result, &[vec![]], Lang::En)).unwrap();
        assert_eq!(v["answers"][0]["todo_ids"][0], "t1");

        // An ordinary question's JSON is the public contract and is left alone.
        let plain = req(vec![q(&["Continue", "End"])]);
        let v: serde_json::Value =
            serde_json::from_str(&render_json(&plain, &result, &[vec![]], Lang::En)).unwrap();
        assert!(v["answers"][0].get("todo_ids").is_none());

        // And a live queue with nothing picked from it has no field either.
        let none = ChannelResult {
            answers: vec![answered(&["Continue"], None, &[])],
            ..result
        };
        let v: serde_json::Value =
            serde_json::from_str(&render_json(&live, &none, &[vec![]], Lang::En)).unwrap();
        assert!(v["answers"][0].get("todo_ids").is_none());
    }

    #[test]
    fn json_merges_images_and_files() {
        let request = req(vec![q(&["A"])]);
        let result = ChannelResult {
            action: ChannelAction::Send,
            answers: vec![answered(&[], Some("note"), &["/tmp/b.md"])],
            source_channel_id: "telegram".into(),
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            interjections: Vec::new(),
        };
        let v: serde_json::Value = serde_json::from_str(&render_json(
            &request,
            &result,
            &[vec!["/tmp/a.png".into()]],
            Lang::En,
        ))
        .unwrap();
        let files = v["answers"][0]["files"].as_array().unwrap();
        assert_eq!(files[0], "/tmp/a.png");
        assert_eq!(files[1], "/tmp/b.md");
        assert_eq!(v["answers"][0]["user_input"], "note");
    }

    // ===== whats-next（spec todo-whats-next D2/D3）=====

    /// whats-next request: suggestions, todo chips, then the final end option.
    fn wn_request() -> AskRequest {
        let mut r = AskRequest::new(
            MessagePrompt::default(),
            vec![Question::new(
                "What should we do next?".into(),
                vec![
                    OptionItem::new("Write docs", false),
                    OptionItem::new("Add tests", true),
                    OptionItem::with_todo("执行待办：修复登录 bug", "id-1"),
                    OptionItem::with_todo("Run todo: 写发布说明", "id-2"),
                    OptionItem::new("End this turn", false),
                ],
            )],
            true,
        );
        r.single = false;
        r.whats_next = true;
        r
    }

    fn wn_result(selected: &[&str], input: Option<&str>) -> ChannelResult {
        ChannelResult {
            action: ChannelAction::Send,
            answers: vec![answered(selected, input, &[])],
            source_channel_id: "popup".into(),
            annotations: Vec::new(),
            attachment_annotations: Vec::new(),
            interjections: Vec::new(),
        }
    }

    #[test]
    fn whats_next_selected_todo_returns_an_assignment_link() {
        let reply = whats_next_reply(
            Lang::En,
            &wn_request(),
            &wn_result(&["执行待办：修复登录 bug"], None),
        );
        assert_eq!(
            reply,
            WhatsNextReply::Task("Please work on [修复登录 bug](askhuman://todo/id-1).".into())
        );
    }

    #[test]
    fn whats_next_todo_with_supplement_joins_with_blank_line() {
        let reply = whats_next_reply(
            Lang::En,
            &wn_request(),
            &wn_result(&["Run todo: 写发布说明"], Some(" 顺带更新截图 ")),
        );
        assert_eq!(
            reply,
            WhatsNextReply::Task(
                "Please work on [写发布说明](askhuman://todo/id-2).\n\n顺带更新截图".into()
            )
        );
    }

    #[test]
    fn whats_next_free_text_only_is_a_new_task() {
        let reply = whats_next_reply(
            Lang::En,
            &wn_request(),
            &wn_result(&[], Some("先跑一遍测试")),
        );
        assert_eq!(reply, WhatsNextReply::Task("先跑一遍测试".into()));
    }

    #[test]
    fn whats_next_suggestion_keeps_ask_option_and_input_blocks() {
        let reply = whats_next_reply(
            Lang::En,
            &wn_request(),
            &wn_result(&["Add tests"], Some(" Cover the edge case ")),
        );
        assert_eq!(
            reply,
            WhatsNextReply::Suggested {
                options: vec!["Add tests".into()],
                user_input: Some("Cover the edge case".into()),
            }
        );
        assert_eq!(
            whats_next_output(&reply, &s(&["/tmp/report.md"]), &[], &[], Lang::En),
            "[selected_options]\nAdd tests\n\n[user_input]\nCover the edge case\n\n[files]\n/tmp/report.md"
        );
    }

    #[test]
    fn whats_next_keeps_all_suggestions_todos_and_supplement() {
        let reply = whats_next_reply(
            Lang::En,
            &wn_request(),
            &wn_result(
                &[
                    "Add tests",
                    "Run todo: 写发布说明",
                    "Write docs",
                    "执行待办：修复登录 bug",
                    "End this turn",
                ],
                Some(" Also check CI "),
            ),
        );
        assert_eq!(
            reply,
            WhatsNextReply::Suggested {
                options: vec!["Write docs".into(), "Add tests".into()],
                user_input: Some("Please work on [修复登录 bug](askhuman://todo/id-1).\n\nPlease work on [写发布说明](askhuman://todo/id-2).\n\nAlso check CI".into()),
            }
        );
        assert_eq!(whats_next_output(&reply, &[], &[], &[], Lang::En),
            "[selected_options]\nWrite docs, Add tests\n\n[user_input]\nPlease work on [修复登录 bug](askhuman://todo/id-1).\n\nPlease work on [写发布说明](askhuman://todo/id-2).\n\nAlso check CI");
    }

    #[test]
    fn whats_next_keeps_every_selected_todo() {
        let reply = whats_next_reply(
            Lang::En,
            &wn_request(),
            &wn_result(&["Run todo: 写发布说明", "执行待办：修复登录 bug"], None),
        );
        assert_eq!(
            reply,
            WhatsNextReply::Task("Please work on [修复登录 bug](askhuman://todo/id-1).\n\nPlease work on [写发布说明](askhuman://todo/id-2).".into())
        );
    }

    #[test]
    fn whats_next_a_task_selection_prevents_an_end_approval() {
        let reply = whats_next_reply(
            Lang::En,
            &wn_request(),
            &wn_result(&["End this turn", "Add tests"], None),
        );
        assert_eq!(
            reply,
            WhatsNextReply::Suggested {
                options: vec!["Add tests".into()],
                user_input: None
            }
        );
    }

    #[test]
    fn whats_next_end_without_text_approves_ending() {
        // 第 19 轮定案：结束 → `[selected_options]` + 结束选项原文（复用 Ask 标准区块）。
        let reply = whats_next_reply(
            Lang::En,
            &wn_request(),
            &wn_result(&["End this turn"], None),
        );
        assert_eq!(reply, WhatsNextReply::End("End this turn".into()));
        assert_eq!(
            whats_next_output(&reply, &[], &[], &[], Lang::En),
            "[selected_options]\nEnd this turn"
        );
    }

    #[test]
    fn whats_next_end_with_text_means_continue() {
        // 「结束＋文字」＝继续：文字是新指令（spec D2 表第 4 行）。
        let reply = whats_next_reply(
            Lang::En,
            &wn_request(),
            &wn_result(&["End this turn"], Some("还有个想法")),
        );
        assert_eq!(reply, WhatsNextReply::Task("还有个想法".into()));
    }

    #[test]
    fn whats_next_cancel_and_empty_submit_keep_asking() {
        let cancel = ChannelResult::cancel("popup");
        assert_eq!(
            whats_next_reply(Lang::En, &wn_request(), &cancel),
            WhatsNextReply::Cancelled
        );
        // 空提交（无选择无文本）同样视为未作答。
        assert_eq!(
            whats_next_reply(Lang::En, &wn_request(), &wn_result(&[], None)),
            WhatsNextReply::Cancelled
        );
        assert!(
            whats_next_output(&WhatsNextReply::Cancelled, &[], &[], &[], Lang::En)
                .starts_with("[status]\n")
        );
    }

    #[test]
    fn whats_next_output_appends_files_block() {
        // 派活 → `[user_input]` + 任务文本（第 19 轮定案）；文件照旧 `[files]` 附后。
        let reply = WhatsNextReply::Task("任务".into());
        assert_eq!(
            whats_next_output(&reply, &s(&["/tmp/a.png"]), &[], &[], Lang::En),
            "[user_input]\n任务\n\n[files]\n/tmp/a.png"
        );
        assert_eq!(
            whats_next_output(&reply, &[], &[], &[], Lang::En),
            "[user_input]\n任务"
        );
    }

    #[test]
    fn json_cancel_has_no_answers() {
        let request = req(vec![q(&["A"])]);
        let result = ChannelResult::cancel("popup");
        let v: serde_json::Value =
            serde_json::from_str(&render_json(&request, &result, &[], Lang::En)).unwrap();
        assert_eq!(v["action"], "cancel");
        assert_eq!(v["channel"], "popup");
        assert!(v.get("answers").is_none());
        // 取消时必须带引导文案，要求模型重新确认。
        assert!(v["status"].as_str().unwrap().contains("must ask again"));
    }

    // ===== notes on the message (spec message-annotations) =====

    fn note(quote: &str, text: &str) -> UserAnnotation {
        UserAnnotation {
            quote: quote.into(),
            note: text.into(),
        }
    }

    fn two_notes() -> Vec<UserAnnotation> {
        vec![
            note("需要同时调整三处表单", "是哪三处？"),
            note("回归测试也已补充", "补在哪个文件里？"),
        ]
    }

    const TWO_NOTES_BLOCK: &str =
        "[user_annotations]\n> 需要同时调整三处表单\n是哪三处？\n\n> 回归测试也已补充\n补在哪个文件里？";

    #[test]
    fn a_single_answer_gets_the_notes_block_after_its_other_blocks() {
        let opts = s(&["方案 2"]);
        let out = aggregate_output(
            Lang::En,
            &[ans(&opts, Some("先按这个做"), &[], &s(&["/tmp/a.md"]))],
            &two_notes(),
            &[],
        );
        assert_eq!(
            out,
            format!(
                "[selected_options]\n方案 2\n\n[user_input]\n先按这个做\n\n[files]\n/tmp/a.md\n\n{TWO_NOTES_BLOCK}"
            )
        );
    }

    #[test]
    fn notes_alone_are_neither_unanswered_nor_a_cancel() {
        // One question.
        let out = aggregate_output(
            Lang::En,
            &[ans(&[], Some("  "), &[], &[])],
            &two_notes(),
            &[],
        );
        assert_eq!(out, TWO_NOTES_BLOCK);
        // Several questions: no `# Qn`, no status lines.
        let out = aggregate_output(
            Lang::En,
            &[ans(&[], None, &[], &[]), ans(&[], None, &[], &[])],
            &two_notes(),
            &[],
        );
        assert_eq!(out, TWO_NOTES_BLOCK);
        // No answers at all (nothing to render) is the same.
        assert_eq!(
            aggregate_output(Lang::En, &[], &two_notes(), &[]),
            TWO_NOTES_BLOCK
        );
    }

    #[test]
    fn several_questions_put_the_notes_after_the_last_one_behind_a_rule() {
        let o1 = s(&["独立会话表"]);
        let out = aggregate_output(
            Lang::En,
            &[ans(&o1, None, &[], &[]), ans(&[], None, &[], &[])],
            &[note(
                "线上还有约 1.2 万条旧会话",
                "这些里面还在活跃的有多少？",
            )],
            &[],
        );
        assert_eq!(
            out,
            "# Q1\n[selected_options]\n独立会话表\n\n---\n\n# Q2\n[status]\nThe user did not answer this question\n\n---\n\n[user_annotations]\n> 线上还有约 1.2 万条旧会话\n这些里面还在活跃的有多少？"
        );
    }

    #[test]
    fn no_notes_leave_every_text_output_as_it_was() {
        let o1 = s(&["A"]);
        assert_eq!(
            aggregate_output(Lang::En, &[ans(&o1, None, &[], &[])], &[], &[]),
            "[selected_options]\nA"
        );
        assert_eq!(
            aggregate_output(Lang::En, &[ans(&[], None, &[], &[])], &[], &[]),
            unanswered_output(Lang::En)
        );
    }

    #[test]
    fn a_long_quote_is_shortened_in_the_text_block_only() {
        let long = "字".repeat(500);
        let notes = [note(&long, "why")];
        let out = aggregate_output(Lang::En, &[ans(&[], None, &[], &[])], &notes, &[]);
        let quote_line = out.lines().nth(1).unwrap();
        assert_eq!(quote_line.chars().count(), 2 + 300);
        assert!(quote_line.contains('…'));
        // JSON keeps the whole quote.
        let result = ChannelResult {
            action: ChannelAction::Send,
            answers: vec![QuestionAnswer::default()],
            source_channel_id: "popup".into(),
            annotations: notes.to_vec(),
            attachment_annotations: Vec::new(),
            interjections: Vec::new(),
        };
        let v: serde_json::Value = serde_json::from_str(&render_json(
            &req(vec![q(&[])]),
            &result,
            &[vec![]],
            Lang::En,
        ))
        .unwrap();
        assert_eq!(v["user_annotations"][0]["quote"], long);
    }

    #[test]
    fn a_status_text_still_comes_last() {
        let out = aggregate_output(Lang::En, &[ans(&[], None, &[], &[])], &two_notes(), &[]);
        let with_status = append_status(&out, "stop asking", false, None);
        assert_eq!(
            with_status,
            format!("{TWO_NOTES_BLOCK}\n\n[status]\nstop asking")
        );
        // Merged interjections are part of the answer, so the status still follows them.
        let interjection = Interjection {
            message: "one more thing".into(),
            ..Default::default()
        };
        let out = aggregate_output(
            Lang::En,
            &[ans(&[], None, &[], &[])],
            &[],
            std::slice::from_ref(&interjection),
        );
        assert_eq!(
            append_status(&out, "stop asking", false, None),
            "[user_interjection]\none more thing\n\n[status]\nstop asking"
        );
    }

    #[test]
    fn json_lists_the_notes_and_notes_alone_are_an_answer_without_answers() {
        let request = req(vec![q(&["A"])]);
        let result = ChannelResult {
            action: ChannelAction::Send,
            answers: vec![QuestionAnswer::default()],
            source_channel_id: "popup".into(),
            annotations: two_notes(),
            attachment_annotations: Vec::new(),
            interjections: Vec::new(),
        };
        let v: serde_json::Value =
            serde_json::from_str(&render_json(&request, &result, &[vec![]], Lang::En)).unwrap();
        assert_eq!(v["action"], "answer");
        assert!(v.get("answers").is_none());
        assert!(v.get("status").is_none());
        assert_eq!(
            v["user_annotations"],
            serde_json::json!([
                {"quote": "需要同时调整三处表单", "note": "是哪三处？"},
                {"quote": "回归测试也已补充", "note": "补在哪个文件里？"},
            ])
        );
        // Next to a real answer the notes sit beside it, with no question index of their own.
        let result = ChannelResult {
            answers: vec![answered(&["A"], None, &[])],
            ..result
        };
        let v: serde_json::Value =
            serde_json::from_str(&render_json(&request, &result, &[vec![]], Lang::En)).unwrap();
        assert_eq!(v["answers"][0]["selected_options"][0], "A");
        assert!(v["user_annotations"][0].get("question_index").is_none());
        // Without notes the key is absent; a cancellation never carries them.
        let plain = ChannelResult {
            annotations: Vec::new(),
            ..result.clone()
        };
        let v: serde_json::Value =
            serde_json::from_str(&render_json(&request, &plain, &[vec![]], Lang::En)).unwrap();
        assert!(v.get("user_annotations").is_none());
        let cancelled = ChannelResult {
            action: ChannelAction::Cancel,
            ..result
        };
        let v: serde_json::Value =
            serde_json::from_str(&render_json(&request, &cancelled, &[], Lang::En)).unwrap();
        assert_eq!(v["action"], "cancel");
        assert!(v.get("user_annotations").is_none());
    }

    fn wn_result_with_notes(selected: &[&str], input: Option<&str>) -> ChannelResult {
        ChannelResult {
            annotations: two_notes(),
            ..wn_result(selected, input)
        }
    }

    #[test]
    fn note_reply_ids_are_distinct_from_annotation_quotes() {
        let mut result = wn_result(&[], None);
        result.interjections.push(Interjection {
            note_id: Some("note-8632f77c".into()),
            message: "continue".into(),
            ..Default::default()
        });
        let expected = "[user_interjection]\nin_reply_to: note-8632f77c\ncontinue";
        assert_eq!(interjection_block(&result.interjections), expected);
        result.interjections[0]
            .annotations
            .push(note("passage", "why?"));
        assert_eq!(
            interjection_block(&result.interjections),
            format!("{expected}\n\n<user_annotations>\n> passage\nwhy?\n</user_annotations>")
        );
        let value: serde_json::Value =
            serde_json::from_str(&render_json(&req(vec![q(&[])]), &result, &[], Lang::En)).unwrap();
        assert_eq!(
            value["user_interjections"][0]["in_reply_to"],
            "note-8632f77c"
        );
    }

    #[test]
    fn interjections_are_last_in_text_and_structured_in_json() {
        let mut result = wn_result(&[], None);
        result.interjections.push(Interjection {
            in_reply_to: Some("Earlier note".into()),
            annotations: vec![note("selected passage", "why?")],
            ..Default::default()
        });
        let expected = concat!(
            "[user_interjection]\n> Earlier note",
            "\n\n<user_annotations>\n> selected passage\nwhy?\n</user_annotations>"
        );
        assert_eq!(
            aggregate_output(Lang::En, &[], &[], &result.interjections),
            expected
        );
        let answer = ans(&[], Some("answer"), &[], &[]);
        assert_eq!(
            aggregate_output(Lang::En, &[answer], &[], &result.interjections),
            format!("[user_input]\nanswer\n\n{expected}")
        );
        let multi = aggregate_output(
            Lang::En,
            &[ans(&[], Some("answer"), &[], &[]), ans(&[], None, &[], &[])],
            &two_notes(),
            &result.interjections,
        );
        assert!(multi.ends_with(&format!("{TWO_NOTES_BLOCK}\n\n{expected}")));

        let request = req(vec![q(&[])]);
        let parse = |result: &ChannelResult| {
            serde_json::from_str::<serde_json::Value>(&render_json(&request, result, &[], Lang::En))
                .unwrap()
        };
        let value = parse(&result);
        assert_eq!(value["action"], "answer");
        assert!(value.get("answers").is_none());
        assert_eq!(
            value["user_interjections"],
            serde_json::json!([{
                "in_reply_to": "Earlier note",
                "message": "",
                "annotations": [{"quote": "selected passage", "note": "why?"}],
                "attachments": []
            }])
        );
        result.action = ChannelAction::Cancel;
        assert!(parse(&result).get("user_interjections").is_none());
        result.action = ChannelAction::Send;
        result.interjections.clear();
        assert!(parse(&result).get("user_interjections").is_none());
    }

    #[test]
    fn whats_next_with_interjection_does_not_approve_end() {
        for selected in [&["End this turn"][..], &[]] {
            let mut result = wn_result(selected, None);
            result.interjections.push(Interjection {
                message: "One more thing".into(),
                ..Default::default()
            });
            let reply = whats_next_reply(Lang::En, &wn_request(), &result);
            assert_eq!(reply, WhatsNextReply::NotesOnly);
            assert_eq!(
                whats_next_output(&reply, &[], &[], &result.interjections, Lang::En),
                "[user_interjection]\nOne more thing"
            );
            result.action = ChannelAction::Cancel;
            assert_eq!(
                whats_next_reply(Lang::En, &wn_request(), &result),
                WhatsNextReply::Cancelled
            );
            assert_eq!(
                whats_next_output(
                    &WhatsNextReply::Cancelled,
                    &[],
                    &[],
                    &result.interjections,
                    Lang::En
                ),
                cancel_output(Lang::En)
            );
        }
    }

    #[test]
    fn whats_next_end_or_an_empty_submit_with_notes_does_not_approve_ending() {
        let end = whats_next_reply(
            Lang::En,
            &wn_request(),
            &wn_result_with_notes(&["End this turn"], None),
        );
        assert_eq!(end, WhatsNextReply::NotesOnly);
        let empty = whats_next_reply(Lang::En, &wn_request(), &wn_result_with_notes(&[], None));
        assert_eq!(empty, WhatsNextReply::NotesOnly);
        // No "End this turn" line: only the notes, after the files when there are any.
        assert_eq!(
            whats_next_output(&end, &[], &two_notes(), &[], Lang::En),
            TWO_NOTES_BLOCK
        );
        assert_eq!(
            whats_next_output(&end, &s(&["/tmp/a.png"]), &two_notes(), &[], Lang::En),
            format!("[files]\n/tmp/a.png\n\n{TWO_NOTES_BLOCK}")
        );
    }

    #[test]
    fn whats_next_tasks_and_suggestions_keep_their_output_and_add_the_notes_last() {
        let task = whats_next_reply(
            Lang::En,
            &wn_request(),
            &wn_result_with_notes(&["End this turn"], Some("还有个想法")),
        );
        assert_eq!(task, WhatsNextReply::Task("还有个想法".into()));
        assert_eq!(
            whats_next_output(&task, &s(&["/tmp/a.png"]), &two_notes(), &[], Lang::En),
            format!("[user_input]\n还有个想法\n\n[files]\n/tmp/a.png\n\n{TWO_NOTES_BLOCK}")
        );
        let suggested = whats_next_reply(
            Lang::En,
            &wn_request(),
            &wn_result_with_notes(&["Add tests"], None),
        );
        assert!(matches!(suggested, WhatsNextReply::Suggested { .. }));
        assert_eq!(
            whats_next_output(&suggested, &[], &two_notes(), &[], Lang::En),
            format!("[selected_options]\nAdd tests\n\n{TWO_NOTES_BLOCK}")
        );
        let todo = whats_next_reply(
            Lang::En,
            &wn_request(),
            &wn_result_with_notes(&["执行待办：修复登录 bug"], None),
        );
        assert_eq!(
            todo,
            WhatsNextReply::Task("Please work on [修复登录 bug](askhuman://todo/id-1).".into())
        );
    }

    #[test]
    fn whats_next_cancel_never_carries_notes() {
        let cancelled = ChannelResult {
            action: ChannelAction::Cancel,
            ..wn_result_with_notes(&[], None)
        };
        let reply = whats_next_reply(Lang::En, &wn_request(), &cancelled);
        assert_eq!(reply, WhatsNextReply::Cancelled);
        assert!(
            whats_next_output(&reply, &[], &two_notes(), &[], Lang::En).starts_with("[status]\n")
        );
    }

    #[test]
    fn whats_next_files_or_images_only_and_end_with_files_do_not_cancel_or_end() {
        // File-only submission must deliver [files] instead of being treated as Cancelled.
        let mut files_only = wn_result(&[], None);
        files_only.answers[0].files = vec!["/Users/me/Downloads/Sample.app".into()];
        let reply = whats_next_reply(Lang::En, &wn_request(), &files_only);
        assert_eq!(reply, WhatsNextReply::FilesOnly);
        assert_eq!(
            whats_next_output(
                &reply,
                &s(&["/Users/me/Downloads/Sample.app"]),
                &[],
                &[],
                Lang::En
            ),
            "[files]\n/Users/me/Downloads/Sample.app"
        );

        // Image-only submission behaves the same way.
        let mut image_only = wn_result(&[], None);
        image_only.answers[0].images = vec![crate::models::ImageAttachment {
            data: "ZmFrZQ==".into(),
            media_type: "image/png".into(),
            filename: Some("shot.png".into()),
        }];
        assert_eq!(
            whats_next_reply(Lang::En, &wn_request(), &image_only),
            WhatsNextReply::FilesOnly
        );

        // Selecting "End this turn" while attaching a file withholds end approval.
        let mut end_with_file = wn_result(&["End this turn"], None);
        end_with_file.answers[0].files = vec!["/tmp/report.pdf".into()];
        let end_reply = whats_next_reply(Lang::En, &wn_request(), &end_with_file);
        assert_eq!(end_reply, WhatsNextReply::FilesOnly);
        assert_eq!(
            whats_next_output(&end_reply, &s(&["/tmp/report.pdf"]), &[], &[], Lang::En),
            "[files]\n/tmp/report.pdf"
        );

        // Explicit cancel still discards files.
        let mut cancelled_with_file = files_only;
        cancelled_with_file.action = ChannelAction::Cancel;
        let cancel_reply = whats_next_reply(Lang::En, &wn_request(), &cancelled_with_file);
        assert_eq!(cancel_reply, WhatsNextReply::Cancelled);
        assert_eq!(
            whats_next_output(
                &cancel_reply,
                &s(&["/Users/me/Downloads/Sample.app"]),
                &[],
                &[],
                Lang::En
            ),
            cancel_output(Lang::En)
        );
    }

    #[test]
    fn whats_next_handoff_is_distinct_terminal_and_overridden_by_tasks_notes_or_files() {
        let mut req = wn_request();
        req.whats_next_handoff = Some(crate::models::WhatsNextHandoff {
            prompt: Some("Start phase 2".into()),
            cmd: None,
        });
        req.questions[0]
            .predefined_options
            .insert(1, crate::models::OptionItem::handoff("Approve & Hand Off"));

        let approved = whats_next_reply(Lang::En, &req, &wn_result(&["Approve & Hand Off"], None));
        assert_eq!(
            approved,
            WhatsNextReply::HandOff("Approve & Hand Off".into())
        );
        assert_eq!(
            whats_next_output(&approved, &[], &[], &[], Lang::En),
            "[selected_options]\nApprove & Hand Off"
        );
        assert_eq!(
            append_whats_next_status("[selected_options]\nApprove & Hand Off", "Launched block:1"),
            "[selected_options]\nApprove & Hand Off\n\n[status]\nLaunched block:1"
        );

        // End option still yields End, not HandOff.
        let ended = whats_next_reply(Lang::En, &req, &wn_result(&["End this turn"], None));
        assert_eq!(ended, WhatsNextReply::End("End this turn".into()));

        // Selecting a suggestion or typing text wins over HandOff.
        let suggested = whats_next_reply(
            Lang::En,
            &req,
            &wn_result(&["Add tests", "Approve & Hand Off"], None),
        );
        assert_eq!(
            suggested,
            WhatsNextReply::Suggested {
                options: s(&["Add tests"]),
                user_input: None,
            }
        );

        // Notes and files withhold handoff approval.
        let with_notes = wn_result_with_notes(&["Approve & Hand Off"], None);
        assert_eq!(
            whats_next_reply(Lang::En, &req, &with_notes),
            WhatsNextReply::NotesOnly
        );
        let mut with_files = wn_result(&["Approve & Hand Off"], None);
        with_files.answers[0].files = vec!["/tmp/a.txt".into()];
        assert_eq!(
            whats_next_reply(Lang::En, &req, &with_files),
            WhatsNextReply::FilesOnly
        );
    }
}
