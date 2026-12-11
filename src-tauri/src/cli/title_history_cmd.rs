//! `AskHuman agents title --history` and `AskHuman agents find`: read the record of how the titles of
//! Agent sessions changed (`docs/specs/session-title-sync.md` §6.6). Both read the history file
//! directly, so neither needs the daemon for the data.

use super::cfgio;
use crate::agents::title_history::{self, FindHit, TitlePeriod, TitleSource};
use crate::agents::AgentKind;
use crate::i18n::Lang;
use serde_json::Value;

const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum FindCommand {
    Help,
    Find {
        query: String,
        limit: usize,
        json: bool,
    },
}

pub(super) fn find_usage(lang: Lang) -> String {
    cfgio::t(
        lang,
        "usage: agents find [--limit N] [--json] [--] <keyword>...\n\n\
         Lists the Agent sessions that have had a title containing every keyword (any case), including\n\
         titles a session no longer has. Most recently active first (default 20).",
        "用法: agents find [--limit N] [--json] [--] <关键词>...\n\n\
         列出曾经（或现在）的标题包含全部关键词（不区分大小写）的 Agent 会话，包括会话已不再使用的旧标题。\n\
         按最近活动排序（默认 20 条）。",
    )
}

pub(super) fn parse_find_args(args: &[String], lang: Lang) -> Result<FindCommand, String> {
    let mut json = false;
    let mut limit = DEFAULT_LIMIT;
    let mut literal = false;
    let mut words: Vec<&str> = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if literal {
            words.push(arg.as_str());
            continue;
        }
        match arg.as_str() {
            "--" => literal = true,
            "--json" => json = true,
            "-h" | "--help" => return Ok(FindCommand::Help),
            "--limit" => {
                let value = iter.next().ok_or_else(|| {
                    cfgio::t(
                        lang,
                        &format!("--limit needs a number\n\n{}", find_usage(lang)),
                        &format!("--limit 需要一个数字\n\n{}", find_usage(lang)),
                    )
                })?;
                limit = parse_limit(value, lang)?;
            }
            flag if flag.starts_with("--limit=") => {
                limit = parse_limit(&flag["--limit=".len()..], lang)?;
            }
            flag if flag.starts_with('-') && flag.len() > 1 => {
                return Err(cfgio::t(
                    lang,
                    &format!("unknown option: {flag}\n\n{}", find_usage(lang)),
                    &format!("未知选项: {flag}\n\n{}", find_usage(lang)),
                ));
            }
            word => words.push(word),
        }
    }
    let query = words.join(" ");
    if query.trim().is_empty() {
        return Err(find_usage(lang));
    }
    Ok(FindCommand::Find { query, limit, json })
}

fn parse_limit(value: &str, lang: Lang) -> Result<usize, String> {
    match value.trim().parse::<usize>() {
        Ok(limit) if (1..=MAX_LIMIT).contains(&limit) => Ok(limit),
        _ => Err(cfgio::t(
            lang,
            &format!("--limit must be a number from 1 to {MAX_LIMIT}: {value}"),
            &format!("--limit 须为 1 到 {MAX_LIMIT} 的数字: {value}"),
        )),
    }
}

pub(super) fn find_cmd(args: &[String], lang: Lang) -> Result<(), String> {
    match parse_find_args(args, lang)? {
        FindCommand::Help => print_line(&find_usage(lang)),
        FindCommand::Find { query, limit, json } => {
            let hits = title_history::find(&query, limit);
            let now = now_secs();
            if json {
                print_line(&render_find_json(&hits));
            } else if hits.is_empty() {
                print_line(&cfgio::t(
                    lang,
                    "No session has had a title matching that.",
                    "没有会话的标题（含历史标题）匹配这些关键词。",
                ));
            } else {
                print_line(&render_find(&hits, &|ms| stamp(ms, now), lang));
            }
        }
    }
    Ok(())
}

/// `agents title --history`: the timeline of the session this process belongs to.
pub(super) fn history_cmd(json: bool, lang: Lang) -> Result<(), String> {
    let (kind, session_id) = current_session(lang)?;
    let periods = title_history::timeline(kind.as_str(), &session_id);
    if json {
        let value = serde_json::json!({
            "agentKind": kind.as_str(),
            "sessionId": session_id,
            "periods": periods,
        });
        print_line(&serde_json::to_string_pretty(&value).unwrap_or_default());
        return Ok(());
    }
    if periods.is_empty() {
        print_line(&cfgio::t(
            lang,
            "No title has been recorded for this session yet.",
            "这个会话还没有记录过标题。",
        ));
        return Ok(());
    }
    let now = now_secs();
    print_line(&render_timeline(
        kind,
        &session_id,
        &periods,
        &|ms| stamp(ms, now),
        lang,
    ));
    Ok(())
}

/// Which session this process runs in: the one the environment names, else the one the running
/// daemon tracks for the Agent process above this one (terminals such as Rex report no id).
fn current_session(lang: Lang) -> Result<(AgentKind, String), String> {
    let context = super::caller_context();
    let kind = context.agent_kind.as_deref().and_then(AgentKind::parse);
    if let (Some(kind), Some(session_id)) = (
        kind,
        context
            .agent_session_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty()),
    ) {
        return Ok((kind, session_id.to_string()));
    }
    let hint = crate::agents::detect::parent_pid(std::process::id());
    let walked = hint.and_then(|pid| match kind {
        Some(kind) => crate::agents::detect::walk_agent_pid(kind, pid).map(|pid| (kind, pid)),
        None => crate::agents::detect::walk_any_agent(pid),
    });
    if let Some((kind, pid)) = walked {
        if let Some(snapshot) = cfgio::block_on(crate::client::agents_snapshot_if_running()) {
            if let Some(session_id) = session_by_pid(&snapshot, kind, pid) {
                return Ok((kind, session_id));
            }
        }
    }
    Err(cfgio::t(
        lang,
        "cannot tell which session this is; run it inside an Agent session, or search with `agents find <keyword>`",
        "无法确定当前会话；请在 Agent 会话内运行，或用 `agents find <关键词>` 搜索",
    ))
}

/// The one live session of `kind` that runs as process `pid`, in a snapshot of the registry.
fn session_by_pid(snapshot: &Value, kind: AgentKind, pid: u32) -> Option<String> {
    let mut matches = snapshot.as_array()?.iter().filter(|record| {
        record.get("kind").and_then(Value::as_str) == Some(kind.as_str())
            && record.get("pid").and_then(Value::as_u64) == Some(u64::from(pid))
            && record.get("state").and_then(Value::as_str) != Some("ended")
    });
    let found = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    found
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn stamp(ms: i64, now_seconds: i64) -> String {
    crate::local_time::minute_stamp(ms.div_euclid(1000), now_seconds).unwrap_or_else(|| "?".into())
}

fn short_id(session_id: &str) -> String {
    session_id.chars().take(8).collect()
}

fn source_label(src: TitleSource, lang: Lang) -> String {
    match src {
        TitleSource::Agent => cfgio::t(lang, "set by the Agent", "Agent 设定"),
        TitleSource::Manual => cfgio::t(lang, "renamed by hand", "手动改名"),
        TitleSource::Auto => cfgio::t(lang, "named automatically", "自动命名"),
        TitleSource::Backfill => cfgio::t(lang, "older records", "历史快照"),
    }
}

fn requests_label(count: usize, lang: Lang) -> String {
    cfgio::t(
        lang,
        &format!("{count} request{}", if count == 1 { "" } else { "s" }),
        &format!("{count} 个请求"),
    )
}

/// When a title was in force: `12-08 23:51 – 12-09 10:02`, or `since 12-08 23:51` while it still is.
fn span(period: &TitlePeriod, stamp: &dyn Fn(i64) -> String, lang: Lang) -> String {
    let from = stamp(period.from_ms);
    match period.to_ms {
        Some(to) => format!("{from} – {}", stamp(to)),
        None => cfgio::t(lang, &format!("since {from}"), &format!("{from} 起")),
    }
}

fn period_detail(period: &TitlePeriod, stamp: &dyn Fn(i64) -> String, lang: Lang) -> String {
    let mut parts = vec![span(period, stamp, lang)];
    if let Some(count) = period.requests {
        parts.push(requests_label(count, lang));
    }
    let separator = cfgio::t(lang, ", ", "，");
    let (open, close) = match lang {
        Lang::En => (" (", ")"),
        Lang::Zh => ("（", "）"),
    };
    format!("{open}{}{close}", parts.join(&separator))
}

pub(super) fn render_timeline(
    kind: AgentKind,
    session_id: &str,
    periods: &[TitlePeriod],
    stamp: &dyn Fn(i64) -> String,
    lang: Lang,
) -> String {
    let mut out = format!(
        "{} {}  {}\n",
        kind.label(),
        short_id(session_id),
        cfgio::t(
            lang,
            &format!(
                "{} title{}, newest first",
                periods.len(),
                if periods.len() == 1 { "" } else { "s" }
            ),
            &format!("共 {} 个标题，最近的在前", periods.len()),
        )
    );
    for period in periods.iter().rev() {
        out.push_str(&format!(
            "  {}{}  [{}]\n",
            period.title,
            period_detail(period, stamp, lang),
            source_label(period.src, lang)
        ));
    }
    out.trim_end().to_string()
}

/// A command that resumes the session, for the Agents whose syntax is known.
fn resume_command(kind: &str, session_id: &str) -> Option<String> {
    let safe = !session_id.is_empty()
        && session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !safe {
        return None;
    }
    match kind {
        "claude" => Some(format!("claude --resume {session_id}")),
        "codex" => Some(format!("codex resume {session_id}")),
        "grok" => Some(format!("grok --resume {session_id}")),
        _ => None,
    }
}

pub(super) fn render_find(hits: &[FindHit], stamp: &dyn Fn(i64) -> String, lang: Lang) -> String {
    let now_label = cfgio::t(lang, "now    ", "当前   ");
    let match_label = cfgio::t(lang, "match  ", "匹配   ");
    let resume_label = cfgio::t(lang, "resume ", "恢复   ");
    let active_label = cfgio::t(lang, "last active", "最近活动");
    let mut blocks = Vec::new();
    for hit in hits {
        let label =
            AgentKind::parse(&hit.agent_kind).map_or(hit.agent_kind.as_str(), |k| k.label());
        let mut head = format!("{label} {}", short_id(&hit.session_id));
        if let Some(project) = &hit.project {
            head.push_str(&format!(" · {project}"));
        }
        head.push_str(&format!(" · {active_label} {}", stamp(hit.last_active_ms)));
        let mut lines = vec![head];
        // The title the session shows now, unless the matching title already is that one.
        let current_matches = hit
            .matches
            .last()
            .is_some_and(|period| period.to_ms.is_none());
        if !current_matches {
            lines.push(format!("  {now_label} {}", hit.current_title));
        }
        for period in &hit.matches {
            lines.push(format!(
                "  {match_label} {}{}  [{}]",
                period.title,
                period_detail(period, stamp, lang),
                source_label(period.src, lang)
            ));
        }
        if let Some(command) = resume_command(&hit.agent_kind, &hit.session_id) {
            lines.push(format!("  {resume_label} {command}"));
        }
        blocks.push(lines.join("\n"));
    }
    blocks.join("\n\n")
}

pub(super) fn render_find_json(hits: &[FindHit]) -> String {
    let items: Vec<Value> = hits
        .iter()
        .map(|hit| {
            let mut value = serde_json::to_value(hit).unwrap_or(Value::Null);
            if let (Some(object), Some(command)) = (
                value.as_object_mut(),
                resume_command(&hit.agent_kind, &hit.session_id),
            ) {
                object.insert("resumeCommand".into(), Value::String(command));
            }
            value
        })
        .collect();
    serde_json::to_string_pretty(&items).unwrap_or_default()
}

fn print_line(s: &str) {
    super::print_line(s);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    fn at(ms: i64) -> String {
        format!("t{ms}")
    }

    fn period(
        title: &str,
        src: TitleSource,
        from: i64,
        to: Option<i64>,
        n: Option<usize>,
    ) -> TitlePeriod {
        TitlePeriod {
            title: title.into(),
            src,
            from_ms: from,
            to_ms: to,
            requests: n,
        }
    }

    fn hit(period: TitlePeriod, current: &str) -> FindHit {
        FindHit {
            agent_kind: "codex".into(),
            session_id: "7ddd0667-aaaa-bbbb-cccc-000000000000".into(),
            project: Some("/work/app".into()),
            current_title: current.into(),
            last_active_ms: 9_000,
            title_count: 2,
            matches: vec![period],
        }
    }

    #[test]
    fn find_takes_keywords_a_limit_and_json() {
        assert_eq!(
            parse_find_args(&args(&["hopper", "mcpx"]), Lang::En).unwrap(),
            FindCommand::Find {
                query: "hopper mcpx".into(),
                limit: DEFAULT_LIMIT,
                json: false
            }
        );
        assert_eq!(
            parse_find_args(&args(&["--json", "--limit", "5", "--", "-x"]), Lang::En).unwrap(),
            FindCommand::Find {
                query: "-x".into(),
                limit: 5,
                json: true
            }
        );
        assert_eq!(
            parse_find_args(&args(&["--limit=7", "a"]), Lang::En).unwrap(),
            FindCommand::Find {
                query: "a".into(),
                limit: 7,
                json: false
            }
        );
        assert_eq!(
            parse_find_args(&args(&["-h"]), Lang::En).unwrap(),
            FindCommand::Help
        );
    }

    #[test]
    fn find_rejects_a_missing_query_a_bad_limit_and_unknown_options() {
        assert!(parse_find_args(&args(&[]), Lang::En)
            .unwrap_err()
            .contains("usage"));
        assert!(parse_find_args(&args(&["  "]), Lang::En).is_err());
        assert!(parse_find_args(&args(&["--limit", "0", "a"]), Lang::En).is_err());
        assert!(parse_find_args(&args(&["--limit", "x", "a"]), Lang::En).is_err());
        assert!(parse_find_args(&args(&["--limit"]), Lang::En).is_err());
        assert!(parse_find_args(&args(&["--nope", "a"]), Lang::En)
            .unwrap_err()
            .contains("unknown option"));
    }

    #[test]
    fn resume_commands_exist_only_for_hosts_with_known_syntax_and_safe_ids() {
        assert_eq!(
            resume_command("claude", "abc-123").as_deref(),
            Some("claude --resume abc-123")
        );
        assert_eq!(
            resume_command("codex", "abc-123").as_deref(),
            Some("codex resume abc-123")
        );
        assert_eq!(
            resume_command("grok", "abc-123").as_deref(),
            Some("grok --resume abc-123")
        );
        assert_eq!(resume_command("cursor", "abc-123"), None);
        assert_eq!(resume_command("codex", "a b; rm"), None);
        assert_eq!(resume_command("codex", ""), None);
    }

    #[test]
    fn a_match_shows_when_it_started_how_many_requests_and_who_named_it() {
        let hits = vec![hit(
            period(
                "Land mcpx managed Hopper",
                TitleSource::Backfill,
                1_000,
                Some(5_000),
                Some(2),
            ),
            "Rename the settings page",
        )];
        let text = render_find(&hits, &at, Lang::En);
        assert!(
            text.starts_with("Codex 7ddd0667 · /work/app · last active t9000\n"),
            "{text}"
        );
        assert!(text.contains("now     Rename the settings page"), "{text}");
        assert!(
            text.contains(
                "match   Land mcpx managed Hopper (t1000 – t5000, 2 requests)  [older records]"
            ),
            "{text}"
        );
        assert!(
            text.ends_with("resume  codex resume 7ddd0667-aaaa-bbbb-cccc-000000000000"),
            "{text}"
        );
    }

    #[test]
    fn the_zh_rendering_reads_like_the_spec_example() {
        let hits = vec![hit(
            period(
                "落地 mcpx 托管 Hopper…",
                TitleSource::Backfill,
                1_000,
                None,
                Some(2),
            ),
            "落地 mcpx 托管 Hopper…",
        )];
        let text = render_find(&hits, &at, Lang::Zh);
        assert!(
            text.contains("匹配    落地 mcpx 托管 Hopper…（t1000 起，2 个请求）  [历史快照]"),
            "{text}"
        );
        // The matching title is the current one, so there is no separate "now" line.
        assert!(!text.contains("当前   "), "{text}");
    }

    #[test]
    fn hosts_without_a_known_resume_command_show_only_the_id() {
        let mut found = hit(
            period("A topic", TitleSource::Auto, 1_000, None, None),
            "A topic",
        );
        found.agent_kind = "cursor".into();
        let text = render_find(&[found], &at, Lang::En);
        assert!(!text.contains("resume"), "{text}");
        assert!(text.starts_with("Cursor 7ddd0667"), "{text}");
        assert!(text.contains("(since t1000)"), "{text}");
    }

    #[test]
    fn the_timeline_lists_the_newest_title_first() {
        let periods = vec![
            period("First", TitleSource::Agent, 1_000, Some(2_000), Some(1)),
            period("Second", TitleSource::Manual, 2_000, None, Some(3)),
        ];
        let text = render_timeline(AgentKind::Claude, "sid-1234567890", &periods, &at, Lang::En);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "Claude Code sid-1234  2 titles, newest first");
        assert_eq!(
            lines[1],
            "  Second (since t2000, 3 requests)  [renamed by hand]"
        );
        assert_eq!(
            lines[2],
            "  First (t1000 – t2000, 1 request)  [set by the Agent]"
        );
    }

    #[test]
    fn the_json_adds_the_resume_command_where_there_is_one() {
        let hits = vec![hit(period("A", TitleSource::Auto, 1, None, Some(1)), "A")];
        let value: Value = serde_json::from_str(&render_find_json(&hits)).unwrap();
        assert_eq!(value[0]["agentKind"], "codex");
        assert_eq!(value[0]["matches"][0]["fromMs"], 1);
        assert_eq!(value[0]["matches"][0]["src"], "auto");
        assert_eq!(
            value[0]["resumeCommand"],
            "codex resume 7ddd0667-aaaa-bbbb-cccc-000000000000"
        );
    }

    #[test]
    fn a_session_is_found_by_the_pid_of_its_live_agent_process_only_when_that_is_unambiguous() {
        let snapshot = serde_json::json!([
            {"kind": "codex", "sessionId": "old", "pid": 42, "state": "ended"},
            {"kind": "codex", "sessionId": "live", "pid": 42, "state": "idle"},
            {"kind": "claude", "sessionId": "other", "pid": 42, "state": "working"},
        ]);
        assert_eq!(
            session_by_pid(&snapshot, AgentKind::Codex, 42).as_deref(),
            Some("live")
        );
        assert_eq!(session_by_pid(&snapshot, AgentKind::Codex, 7), None);
        let twice = serde_json::json!([
            {"kind": "codex", "sessionId": "a", "pid": 42, "state": "idle"},
            {"kind": "codex", "sessionId": "b", "pid": 42, "state": "working"},
        ]);
        assert_eq!(session_by_pid(&twice, AgentKind::Codex, 42), None);
    }
}
