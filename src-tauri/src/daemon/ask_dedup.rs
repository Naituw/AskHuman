//! 重复提问收敛（spec `docs/specs/duplicate-ask-coalescing.md`）：会话键、提问指纹、
//! 答案重放缓存与重放标注。
//!
//! Agent 侧的一轮对话被中断（手动打断 / 连接失败）后往往会原样重发同一个提问，而被中断的
//! `AskHuman` 进程不会被杀掉，旧卡片仍然有效——于是同一个问题在人面前叠成多张卡。本模块提供
//! 判定「这两次调用是同一个提问」所需的纯逻辑：daemon 据此把新调用合流到在途请求上，或直接
//! 重放刚刚给过的答案。

use crate::app::RenderOutcome;
use crate::i18n::Lang;
use crate::ipc::TaskRequest;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// 重放窗口：答完这么久之内的相同提问直接拿旧答案（spec D5）。
pub const REPLAY_WINDOW: Duration = Duration::from_secs(300);

/// 重放缓存最多保留多少个会话（LRU 淘汰，spec D5）。
pub const REPLAY_MAX_SESSIONS: usize = 64;

/// 指纹字段分隔符：正常内容里不会出现的控制字符，避免相邻字段拼接产生歧义。
const SEP: &str = "\u{1}";

/// 会话键（spec D1）：真实 agent session 优先，退到 MCP 实例 id；都没有则不参与收敛。
/// 两类键带前缀，避免不同来源的字符串偶然相等。
pub fn session_key(task: &TaskRequest) -> Option<String> {
    if task.r#async {
        return None;
    }
    conversation_key(task)
}

/// The key of the Agent conversation a task belongs to, notes included. A note never takes part in
/// coalescing or replay itself ([`session_key`] is `None` for it), but it does belong to the
/// conversation whose replayable answer it supersedes.
pub fn conversation_key(task: &TaskRequest) -> Option<String> {
    super::away::session_key_of(task)
}

/// 提问指纹（spec D2）：共享 message、附件、每题文本与选项、全局模式位全部逐字一致才相同。
/// 只做首尾空白归一化，不做相似度匹配——两次 whats-next 的固定问题相同而报告不同，
/// 宽松匹配会把它们错误合流。
///
/// This strict form is what the replay cache compares (D5): an answer that was already
/// handed to the agent is only replayed for a byte-identical ask.
pub fn fingerprint(task: &TaskRequest) -> String {
    fingerprint_of(task, false)
}

/// Fingerprint used to attach a repeated call to a card that is still waiting for the human
/// (spec D2 "todo-composed asks" / D3).
///
/// It equals [`fingerprint`] for every ordinary ask. For the cards AskHuman composes itself from
/// the live todo queue (whats-next and Stop confirmation), it leaves out what the queue decides:
/// the question text (a fixed sentence plus the "N more not listed" note) and the todo chips
/// (options carrying a todo id). Everything the caller supplied (the report, attachments, `-o`
/// suggestions, the built-in options and the mode bits) is still compared verbatim, so two
/// handoffs with different reports stay two cards.
///
/// Why: when the agent's turn is interrupted and the same command is re-sent, the queue may have
/// changed in between (a todo was added, finished or reordered), and the strict fingerprint would
/// then show a second card for what is the same question.
pub fn coalesce_fingerprint(task: &TaskRequest) -> String {
    fingerprint_of(task, true)
}

/// True for the asks whose question text and todo chips AskHuman builds from the todo queue.
fn composes_todo_question(task: &TaskRequest) -> bool {
    task.whats_next || task.popup_kind() == crate::ipc::PopupRequestKind::Stop
}

fn fingerprint_of(task: &TaskRequest, ignore_todo_queue: bool) -> String {
    let relaxed = ignore_todo_queue && composes_todo_question(task);
    let mut hasher = Sha256::new();
    let mut feed = |value: &str| {
        hasher.update(value.trim().as_bytes());
        hasher.update(SEP.as_bytes());
    };

    if let Some(id) = &task.native_request_id {
        feed("native");
        feed(id);
    }
    feed(&task.message.text);
    for file in &task.message.files {
        feed(&file.path);
    }
    feed("questions");
    for question in &task.questions {
        if !relaxed {
            feed(&question.message);
            if question.omitted_todos > 0 {
                feed("omitted");
                feed(&question.omitted_todos.to_string());
            }
        }
        for option in &question.predefined_options {
            if relaxed && option.todo_id.is_some() {
                continue;
            }
            feed(&option.text);
            feed(if option.recommended { "1" } else { "0" });
            feed(option.todo_id.as_deref().unwrap_or(""));
        }
        feed("/q");
    }
    feed("modes");
    feed(if task.popup_kind() == crate::ipc::PopupRequestKind::Stop {
        "stop"
    } else {
        "ask"
    });
    feed(if task.is_markdown { "1" } else { "0" });
    feed(if task.select_only { "1" } else { "0" });
    feed(if task.single { "1" } else { "0" });
    feed(if task.whats_next { "1" } else { "0" });
    feed(match task.output_format {
        crate::models::OutputFormat::Text => "text",
        crate::models::OutputFormat::Json => "json",
    });
    if task.ask_user_question {
        feed("askUserQuestion");
    }

    // A Codex answer can contain a numbered Feishu message. Neither a
    // concurrent follower nor a replay may deliver it to another agent
    // using the same opaque session ID.
    #[cfg(target_os = "macos")]
    if task
        .agent_session_id
        .as_deref()
        .is_some_and(|id| !id.trim().is_empty())
        && task
            .agent_kind
            .as_deref()
            .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("codex"))
    {
        feed("codex");
    }

    format!("{:x}", hasher.finalize())
}

/// 一条已完成问答的重放记录。
#[derive(Clone)]
pub struct ReplayEntry {
    pub fingerprint: String,
    pub outcome: RenderOutcome,
    pub request_id: String,
    pub finished_at: Instant,
}

/// 命中重放时返回的内容：结果本体 + 距离作答过去了多久。
pub struct ReplayHit {
    pub outcome: RenderOutcome,
    pub request_id: String,
    pub ago: Duration,
}

/// 每会话只留最近一条已完成问答的重放缓存（仅内存，spec D5）。
#[derive(Default)]
pub struct ReplayCache {
    entries: HashMap<String, ReplayEntry>,
    /// 访问顺序（队尾最新），用于 LRU 淘汰。
    order: Vec<String>,
}

impl ReplayCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记录一次真实作答的结果（覆盖该会话的上一条）。
    pub fn put(&mut self, session_key: &str, entry: ReplayEntry) {
        self.entries.insert(session_key.to_string(), entry);
        self.touch(session_key);
        while self.order.len() > REPLAY_MAX_SESSIONS {
            let oldest = self.order.remove(0);
            self.entries.remove(&oldest);
        }
    }

    /// 窗口内的同指纹命中；过期项顺手清理。
    pub fn get_fresh(
        &mut self,
        session_key: &str,
        fingerprint: &str,
        now: Instant,
    ) -> Option<ReplayHit> {
        let entry = self.entries.get(session_key)?;
        let ago = now.saturating_duration_since(entry.finished_at);
        if ago > REPLAY_WINDOW {
            self.invalidate(session_key);
            return None;
        }
        if entry.fingerprint != fingerprint {
            return None;
        }
        let hit = ReplayHit {
            outcome: entry.outcome.clone(),
            request_id: entry.request_id.clone(),
            ago,
        };
        self.touch(session_key);
        Some(hit)
    }

    /// Forgets the session's entry. Once the Agent has sent a note after the answer was handed out,
    /// it has moved on: the same question again is a new question and must reach the human.
    pub fn invalidate(&mut self, session_key: &str) {
        self.entries.remove(session_key);
        self.order.retain(|key| key != session_key);
    }

    fn touch(&mut self, session_key: &str) {
        self.order.retain(|key| key != session_key);
        self.order.push(session_key.to_string());
    }
}

/// 给重放结果打上说明（spec D7）：复用既有的 `status` 载体，文本加 `[status]` 区块，
/// JSON 填 `status` 字段（`action` 保持原值——重放的是一次作答，不是取消）。
pub fn mark_replayed(
    outcome: &RenderOutcome,
    ago: Duration,
    json: bool,
    lang: Lang,
) -> RenderOutcome {
    let note = replay_note(ago, lang);
    let stdout = if json {
        match serde_json::from_str::<serde_json::Value>(&outcome.stdout) {
            Ok(serde_json::Value::Object(mut map)) => {
                // A directive or a supervisor inbox notice can already occupy this field.
                let note = match map.get("status").and_then(serde_json::Value::as_str) {
                    Some(status) if !status.trim().is_empty() => format!("{status}\n{note}"),
                    _ => note,
                };
                map.insert("status".into(), serde_json::Value::String(note));
                serde_json::to_string(&serde_json::Value::Object(map))
                    .unwrap_or_else(|_| outcome.stdout.clone())
            }
            // 不是对象或解析失败：原样返回，绝不产出坏 JSON。
            _ => outcome.stdout.clone(),
        }
    } else {
        format!(
            "{}\n{}\n\n{}",
            crate::cli::output::MARKER_STATUS,
            note,
            outcome.stdout
        )
    };
    RenderOutcome {
        stdout,
        stderr: outcome.stderr.clone(),
        exit_code: outcome.exit_code,
    }
}

fn replay_note(ago: Duration, lang: Lang) -> String {
    let secs = ago.as_secs().max(1);
    crate::i18n::tr(lang, "status.replayed").replace("{n}", &secs.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{FileAttachment, MessagePrompt, OptionItem, OutputFormat, Question};

    fn attachment(path: &str) -> FileAttachment {
        FileAttachment {
            path: path.into(),
            name: "a.png".into(),
            size: 1,
            is_image: true,
        }
    }

    fn task() -> TaskRequest {
        TaskRequest {
            caller_cwd: None,
            native_request_id: None,
            message: MessagePrompt {
                development: None,
                text: "hello".into(),
                files: vec![attachment("/tmp/a.png")],
            },
            questions: vec![Question::new(
                "go on?".into(),
                vec![OptionItem {
                    text: "yes".into(),
                    recommended: true,
                    todo_id: None,
                    todo_text: None,
                    todo_attachments: Vec::new(),
                }],
            )],
            is_markdown: true,
            source: "Cursor".into(),
            lang: "zh".into(),
            project: "/tmp/proj".into(),
            select_only: false,
            single: false,
            output_format: OutputFormat::Text,
            record_history: true,
            stop_confirmation: false,
            agent_kind: Some("cursor".into()),
            agent_session_id: Some("session-1".into()),
            agent_session_candidate: None,
            mcp_instance_id: None,
            agent_pid: None,
            caller_pid: 0,
            from_mcp: false,
            whats_next: false,
            r#async: false,
            note_id: None,
            ask_user_question: false,
            escalate: false,
            escalation_reason: None,
            perf_id: String::new(),
            perf_autodismiss: false,
        }
    }

    fn outcome(text: &str) -> RenderOutcome {
        RenderOutcome {
            stdout: text.into(),
            stderr: None,
            exit_code: 0,
        }
    }

    #[test]
    fn native_request_identity_prevents_previous_answer_replay() {
        let mut first = task();
        first.native_request_id = Some("owner:request-1".into());
        let mut next = first.clone();
        next.native_request_id = Some("owner:request-2".into());
        assert_ne!(fingerprint(&first), fingerprint(&next));
        assert_eq!(session_key(&first), session_key(&next));
    }

    #[test]
    fn stop_and_ordinary_asks_never_coalesce_or_replay_each_other() {
        let ordinary = task();
        let mut stop = ordinary.clone();
        stop.stop_confirmation = true;
        assert_ne!(fingerprint(&ordinary), fingerprint(&stop));

        let mut legacy_stop = ordinary;
        legacy_stop.record_history = false;
        assert_eq!(fingerprint(&legacy_stop), fingerprint(&stop));
    }

    #[test]
    fn session_key_prefers_agent_session_then_mcp_instance() {
        let mut t = task();
        assert_eq!(session_key(&t).as_deref(), Some("sid:session-1"));

        t.agent_session_id = Some("   ".into());
        t.mcp_instance_id = Some("inst-9".into());
        assert_eq!(session_key(&t).as_deref(), Some("mcp:inst-9"));

        t.mcp_instance_id = None;
        assert!(session_key(&t).is_none());

        // 两类键不互相碰撞。
        let mut a = task();
        a.agent_session_id = Some("x".into());
        let mut b = task();
        b.agent_session_id = None;
        b.mcp_instance_id = Some("x".into());
        assert_ne!(session_key(&a), session_key(&b));
    }

    #[test]
    fn a_note_belongs_to_its_conversation_without_taking_part_in_dedup() {
        let ask = task();
        let mut note = ask.clone();
        note.r#async = true;
        assert!(session_key(&note).is_none());
        assert_eq!(conversation_key(&note), session_key(&ask));
        assert_eq!(conversation_key(&ask), session_key(&ask));

        let mut anonymous = note.clone();
        anonymous.agent_session_id = None;
        anonymous.mcp_instance_id = None;
        assert!(conversation_key(&anonymous).is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn coalescing_and_replay_cannot_share_numbered_codex_input_with_another_agent() {
        for whats_next in [false, true] {
            let mut original = task();
            original.agent_kind = Some("codex".into());
            original.whats_next = whats_next;
            let mut other = original.clone();
            for kind in [None, Some("claude")] {
                other.agent_kind = kind.map(str::to_owned);
                assert_eq!(session_key(&original), session_key(&other));
                assert_ne!(fingerprint(&original), fingerprint(&other));
                assert_ne!(
                    coalesce_fingerprint(&original),
                    coalesce_fingerprint(&other)
                );
            }
            other.agent_kind = Some(" Codex ".into());
            assert_eq!(fingerprint(&original), fingerprint(&other));
            assert_eq!(
                coalesce_fingerprint(&original),
                coalesce_fingerprint(&other)
            );
        }
    }

    #[test]
    fn fingerprint_ignores_only_surrounding_whitespace() {
        let base = fingerprint(&task());

        let mut padded = task();
        padded.message.text = "  hello \n".into();
        padded.questions[0].message = "go on?  ".into();
        assert_eq!(fingerprint(&padded), base);

        // 与提问内容无关的传输字段不进指纹。
        let mut other_caller = task();
        other_caller.source = "Codex".into();
        other_caller.project = "/tmp/elsewhere".into();
        other_caller.caller_pid = 4242;
        other_caller.perf_id = "perf".into();
        assert_eq!(fingerprint(&other_caller), base);
    }

    #[test]
    fn fingerprint_separates_every_content_and_mode_field() {
        let base = fingerprint(&task());

        let mut message = task();
        message.message.text = "hello!".into();
        assert_ne!(fingerprint(&message), base);

        let mut files = task();
        files.message.files = vec![attachment("/tmp/b.png")];
        assert_ne!(fingerprint(&files), base);

        let mut question = task();
        question.questions[0].message = "go on??".into();
        assert_ne!(fingerprint(&question), base);

        let mut option = task();
        option.questions[0].predefined_options[0].text = "no".into();
        assert_ne!(fingerprint(&option), base);

        let mut recommended = task();
        recommended.questions[0].predefined_options[0].recommended = false;
        assert_ne!(fingerprint(&recommended), base);

        let mut todo = task();
        todo.questions[0].predefined_options[0].todo_id = Some("t-1".into());
        assert_ne!(fingerprint(&todo), base);

        let mut markdown = task();
        markdown.is_markdown = false;
        assert_ne!(fingerprint(&markdown), base);

        let mut select_only = task();
        select_only.select_only = true;
        assert_ne!(fingerprint(&select_only), base);

        let mut single = task();
        single.single = true;
        assert_ne!(fingerprint(&single), base);

        let mut whats_next = task();
        whats_next.whats_next = true;
        assert_ne!(fingerprint(&whats_next), base);

        let mut json = task();
        json.output_format = OutputFormat::Json;
        assert_ne!(fingerprint(&json), base);
    }

    #[test]
    fn fingerprint_does_not_confuse_field_boundaries() {
        let mut split = task();
        split.message.text = "ab".into();
        split.questions[0].message = "c".into();
        let mut merged = task();
        merged.message.text = "a".into();
        merged.questions[0].message = "bc".into();
        assert_ne!(fingerprint(&split), fingerprint(&merged));
    }

    fn todo_chip(id: &str) -> OptionItem {
        OptionItem {
            text: format!("Run todo: {id}"),
            recommended: false,
            todo_id: Some(id.into()),
            todo_text: Some(id.into()),
            todo_attachments: Vec::new(),
        }
    }

    fn plain_option(text: &str) -> OptionItem {
        OptionItem {
            text: text.into(),
            recommended: false,
            todo_id: None,
            todo_text: None,
            todo_attachments: Vec::new(),
        }
    }

    /// A card whose question and chips AskHuman builds from the todo queue: the caller's report
    /// and suggestion, then the queue's chips, then the built-in end option.
    fn todo_composed(
        kind: &str,
        report: &str,
        suggestion: &str,
        chips: &[&str],
        note: &str,
    ) -> TaskRequest {
        let mut t = task();
        match kind {
            "whats-next" => t.whats_next = true,
            "stop" => t.stop_confirmation = true,
            _ => unreachable!(),
        }
        t.message.text = report.into();
        let mut options = vec![plain_option(suggestion)];
        options.extend(chips.iter().map(|id| todo_chip(id)));
        options.push(plain_option("End"));
        t.questions[0].message = format!("What next?{note}");
        t.questions[0].predefined_options = options;
        t
    }

    #[test]
    fn coalesce_fingerprint_is_the_strict_fingerprint_for_ordinary_asks() {
        let base = task();
        assert_eq!(coalesce_fingerprint(&base), fingerprint(&base));

        // An ordinary ask never gets the todo-queue exemption, whatever its options carry.
        let mut with_chip = task();
        with_chip.questions[0]
            .predefined_options
            .push(todo_chip("t-1"));
        assert_ne!(
            coalesce_fingerprint(&with_chip),
            coalesce_fingerprint(&base)
        );
        let mut reworded = task();
        reworded.questions[0].message = "go on??".into();
        assert_ne!(coalesce_fingerprint(&reworded), coalesce_fingerprint(&base));
    }

    #[test]
    fn coalesce_fingerprint_ignores_the_todo_queue_on_whats_next_and_stop_cards() {
        for kind in ["whats-next", "stop"] {
            let first = todo_composed(kind, "done A", "Write docs", &["t-1", "t-2", "t-3"], "");
            // Same command re-sent after the queue changed: other chips and omitted IM todos.
            let mut resent = todo_composed(kind, "done A", "Write docs", &["t-2", "t-9"], "");
            resent.questions[0].omitted_todos = 4;
            assert_eq!(
                coalesce_fingerprint(&first),
                coalesce_fingerprint(&resent),
                "{kind}: the queue must not make a re-sent ask look different"
            );
            // The replay cache keeps comparing the strict form.
            assert_ne!(fingerprint(&first), fingerprint(&resent), "{kind}");

            // What the caller supplied still separates two asks.
            for other in [
                todo_composed(kind, "done B", "Write docs", &["t-1"], ""),
                todo_composed(kind, "done A", "Write tests", &["t-1"], ""),
            ] {
                assert_ne!(
                    coalesce_fingerprint(&first),
                    coalesce_fingerprint(&other),
                    "{kind}"
                );
            }
            let mut select_only = first.clone();
            select_only.select_only = true;
            assert_ne!(
                coalesce_fingerprint(&first),
                coalesce_fingerprint(&select_only),
                "{kind}"
            );
        }
    }

    #[test]
    fn coalesce_fingerprint_keeps_whats_next_and_stop_apart() {
        let whats_next = todo_composed("whats-next", "done", "Go", &["t-1"], "");
        let stop = todo_composed("stop", "done", "Go", &["t-1"], "");
        assert_ne!(
            coalesce_fingerprint(&whats_next),
            coalesce_fingerprint(&stop)
        );
    }

    #[test]
    fn legacy_stop_requests_get_the_same_exemption() {
        // Older clients mark a Stop card with `record_history = false` instead.
        let mut a = todo_composed("stop", "done", "Go", &["t-1"], "");
        let mut b = todo_composed("stop", "done", "Go", &["t-2"], "\n\nmore");
        for t in [&mut a, &mut b] {
            t.stop_confirmation = false;
            t.record_history = false;
        }
        assert_eq!(coalesce_fingerprint(&a), coalesce_fingerprint(&b));
    }

    fn entry(fp: &str, text: &str, finished_at: Instant) -> ReplayEntry {
        ReplayEntry {
            fingerprint: fp.into(),
            outcome: outcome(text),
            request_id: "req".into(),
            finished_at,
        }
    }

    #[test]
    fn replay_cache_hits_only_within_window_and_same_fingerprint() {
        let now = Instant::now();
        let mut cache = ReplayCache::new();
        cache.put("sid:a", entry("fp", "answer", now));

        let hit = cache.get_fresh("sid:a", "fp", now).expect("fresh hit");
        assert_eq!(hit.outcome.stdout, "answer");
        assert!(cache.get_fresh("sid:a", "other-fp", now).is_none());
        assert!(cache.get_fresh("sid:b", "fp", now).is_none());

        let expired = now + REPLAY_WINDOW + Duration::from_secs(1);
        assert!(cache.get_fresh("sid:a", "fp", expired).is_none());
        // 过期项已被清理。
        assert!(cache.get_fresh("sid:a", "fp", now).is_none());
    }

    #[test]
    fn invalidating_a_session_drops_only_its_entry() {
        let now = Instant::now();
        let mut cache = ReplayCache::new();
        cache.put("sid:a", entry("fp", "a", now));
        cache.put("sid:b", entry("fp", "b", now));

        cache.invalidate("sid:a");
        assert!(cache.get_fresh("sid:a", "fp", now).is_none());
        assert_eq!(
            cache.get_fresh("sid:b", "fp", now).unwrap().outcome.stdout,
            "b"
        );

        // Unknown sessions are a no-op, and a later answer is cached again.
        cache.invalidate("sid:unknown");
        cache.put("sid:a", entry("fp", "again", now));
        assert_eq!(
            cache.get_fresh("sid:a", "fp", now).unwrap().outcome.stdout,
            "again"
        );
    }

    #[test]
    fn replay_cache_keeps_one_entry_per_session_and_evicts_lru() {
        let now = Instant::now();
        let mut cache = ReplayCache::new();
        cache.put("sid:a", entry("fp1", "first", now));
        cache.put("sid:a", entry("fp2", "second", now));
        assert!(cache.get_fresh("sid:a", "fp1", now).is_none());
        assert_eq!(
            cache.get_fresh("sid:a", "fp2", now).unwrap().outcome.stdout,
            "second"
        );

        for i in 0..REPLAY_MAX_SESSIONS {
            cache.put(&format!("sid:{i}"), entry("fp", "x", now));
        }
        // `sid:a` 是最久未访问的，已被淘汰。
        assert!(cache.get_fresh("sid:a", "fp2", now).is_none());
        assert!(cache
            .get_fresh(&format!("sid:{}", REPLAY_MAX_SESSIONS - 1), "fp", now)
            .is_some());
    }

    #[test]
    fn mark_replayed_prepends_status_block_in_text_mode() {
        let marked = mark_replayed(
            &outcome("[user_input]\nyes"),
            Duration::from_secs(12),
            false,
            Lang::Zh,
        );
        assert!(marked.stdout.starts_with("[status]\n"));
        assert!(marked.stdout.contains("12 秒前"));
        assert!(marked.stdout.ends_with("[user_input]\nyes"));
        assert_eq!(marked.exit_code, 0);
    }

    #[test]
    fn mark_replayed_fills_status_field_in_json_mode() {
        let marked = mark_replayed(
            &outcome(r#"{"action":"answer","answers":[]}"#),
            Duration::from_secs(3),
            true,
            Lang::En,
        );
        let value: serde_json::Value = serde_json::from_str(&marked.stdout).expect("valid json");
        assert_eq!(value["action"], "answer");
        assert!(value["status"].as_str().unwrap().contains("3s ago"));
    }

    #[test]
    fn a_json_replay_keeps_directive_and_inbox_guidance() {
        let answer = outcome(
            r#"{"answered_by":"supervisor","status":"directive\ninbox","directive":"mute"}"#,
        );
        let marked = mark_replayed(&answer, Duration::from_secs(3), true, Lang::En);
        let value: serde_json::Value = serde_json::from_str(&marked.stdout).unwrap();
        assert_eq!(value["answered_by"], "supervisor");
        assert_eq!(value["directive"], "mute");
        let status = value["status"].as_str().unwrap();
        assert!(status.starts_with("directive\ninbox\n"));
        assert!(status.contains("3s ago"));
    }

    #[test]
    fn mark_replayed_leaves_unparsable_json_untouched() {
        let marked = mark_replayed(&outcome("not json"), Duration::from_secs(1), true, Lang::En);
        assert_eq!(marked.stdout, "not json");
    }
}
