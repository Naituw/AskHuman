//! 提问参数解析（纯逻辑，可单测）。
//!
//! 模型：第一个位置参数是共享 Message；`-q` 声明实际问题。
//! 完全没有 `-q` 时，第一个参数等价于 `-q`（`AskHuman "X"` ≡ `AskHuman -q "X"`），
//! 被提升为唯一问题，其前置 `-o` 归该问题；`-f` 始终归 Message（位置不限）。

/// 单个预定义选项的原始参数（解析层结构，避免依赖 models）。
#[derive(Debug, Clone, PartialEq)]
pub struct OptArg {
    pub text: String,
    /// 由 `-o!` / `--option!` 声明：该选项是提问方的推荐答案。
    pub recommended: bool,
}

/// 单个问题的原始参数（路径未解析/校验）。
#[derive(Debug, Clone, PartialEq)]
pub struct QuestionArgs {
    pub message: String,
    pub options: Vec<OptArg>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AskArgs {
    /// 共享 Message 文本（无 `-q` 时为空——其内容已提升进 `questions`）。
    pub message_text: String,
    /// `-f`/`--file` 给出的原始路径（按出现顺序，归 Message，未做解析/校验）。
    pub message_files: Vec<String>,
    /// 问题列表（解析+归一化后恒 ≥1；`whats_next` 时恒空，由调用层生成固定问题）。
    pub questions: Vec<QuestionArgs>,
    /// 严格选择：禁用自由文本 / 回复附件，只能勾选预设项（全局）。
    pub select_only: bool,
    /// 单选：每题恰好一个选择（默认多选，全局）。
    pub single: bool,
    /// 结果输出格式（全局）。
    pub output_format: crate::models::OutputFormat,
    /// `--no-reply` (the old name `--async` still works): the message is a note the Agent does
    /// not wait on (`docs/specs/agent-notes.md`); it has no question of its own. The field and
    /// everything stored or sent keep the name `async` (docs/specs/ask-call-shapes.md D12).
    pub is_async: bool,
    /// whats-next request (spec todo-whats-next D2): Message is an optional completion report;
    /// the question is fixed, while `-o`/`-o!` supply optional suggested tasks before todos.
    pub whats_next: bool,
    /// Suggested whats-next tasks from `-o`/`-o!`; always empty for ordinary asks.
    pub whats_next_options: Vec<OptArg>,
    /// Optional handoff payload enabling "Approve & Hand Off" on a `--whats-next` card.
    pub whats_next_handoff: Option<crate::models::WhatsNextHandoff>,
    /// A legacy bare `--escalate`; retained to return guidance instead of silently delivering.
    pub escalate: bool,
    /// A supplied reason, including an empty value that needs migration guidance.
    pub escalation_reason: Option<String>,
}

#[cfg(test)]
pub fn parse_ask(
    args: &[String],
    lang: crate::i18n::Lang,
    stdin_message: Option<String>,
    notes: bool,
) -> Result<AskArgs, String> {
    parse_ask_with_input(args, lang, || stdin_message.unwrap_or_default(), notes)
}

/// 解析 `AskHuman <Message> [-f <path>] [-q <text> [-o <opt>] ...]`。
///
/// 规则：
/// - 第一个位置参数 = Message 文本；无任何 `-q` 时它被提升为唯一问题。
/// - `-o` 归「最近声明的问题」；存在 `-q` 时不能出现在第一个 `-q` 之前。
///   `-o!` / `--option!` 同 `-o`，且把该选项标记为推荐（一题可多个）。
/// - `-f` 始终归 Message（位置不限）。
/// - `-m` / `--message` and `--stdin` can supply the same message anywhere. Read stdin only
///   after checking for conflicting sources, so a bad command never waits for piped input.
///
/// 失败时返回按 `lang` 本地化的错误描述。
pub(super) fn parse_ask_with_input(
    args: &[String],
    lang: crate::i18n::Lang,
    read_stdin: impl FnOnce() -> String,
    notes: bool,
) -> Result<AskArgs, String> {
    use crate::i18n::tr;
    enum Message<'a> {
        Positional(&'a str),
        Flag(&'a str),
        Stdin,
    }
    let mut message = None;
    let mut message_files: Vec<String> = Vec::new();
    let mut questions: Vec<QuestionArgs> = Vec::new();
    // 无 `-q` 时，位于第一个参数之后的 `-o` 暂存于此，归一化时挂到被提升的问题。
    let mut lead_options: Vec<OptArg> = Vec::new();
    let mut select_only = false;
    let mut single = false;
    let mut output_format = crate::models::OutputFormat::Text;
    let mut output_explicit = false;
    let mut is_async = false;
    let mut whats_next = false;
    let mut handoff_prompt: Option<String> = None;
    let mut handoff_cmd: Option<String> = None;
    let mut escalate = false;
    let mut escalation_reason = None;

    let mut seen_question_flag = false;
    // 预扫描：是否存在任一 `-q`。决定 `-o` 在题前是报错还是归 Message（被提升的问题）。
    let has_q = args.iter().any(|a| a == "-q" || a == "--question");

    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        match arg.as_str() {
            "-q" | "--question" => {
                if i + 1 >= args.len() {
                    return Err(tr(lang, "cli.optionMissingValue").replace("{opt}", arg));
                }
                questions.push(QuestionArgs {
                    message: args[i + 1].clone(),
                    options: Vec::new(),
                });
                seen_question_flag = true;
                i += 2;
            }
            "-o" | "--option" | "-o!" | "--option!" => {
                if i + 1 >= args.len() {
                    return Err(tr(lang, "cli.optionMissingValue").replace("{opt}", arg));
                }
                let value = OptArg {
                    text: args[i + 1].clone(),
                    recommended: arg.ends_with('!'),
                };
                match questions.last_mut() {
                    Some(q) => q.options.push(value),
                    None => {
                        if has_q {
                            // 存在 -q 时，-o 不能出现在第一个 -q 之前。
                            return Err(tr(lang, "cli.optionBeforeQuestion").replace("{opt}", arg));
                        }
                        // 无 `-q`：暂存，归一化时归属被提升的问题。
                        lead_options.push(value);
                    }
                }
                i += 2;
            }
            "-f" | "--file" => {
                if i + 1 >= args.len() {
                    return Err(tr(lang, "cli.optionMissingValue").replace("{opt}", arg));
                }
                message_files.push(args[i + 1].clone());
                i += 2;
            }
            "--select-only" => {
                select_only = true;
                i += 1;
            }
            "--single" => {
                single = true;
                i += 1;
            }
            "--output" => {
                if i + 1 >= args.len() {
                    return Err(tr(lang, "cli.optionMissingValue").replace("{opt}", arg));
                }
                output_explicit = true;
                output_format = match args[i + 1].as_str() {
                    "text" => crate::models::OutputFormat::Text,
                    "json" => crate::models::OutputFormat::Json,
                    other => {
                        return Err(
                            tr(lang, "cli.unsupportedOutputFormat").replace("{value}", other)
                        )
                    }
                };
                i += 2;
            }
            "-m" | "--message" | "--stdin" => {
                if message.is_some() {
                    return Err(tr(lang, "cli.messageConflict").to_string());
                }
                message = Some(if arg == "--stdin" {
                    Message::Stdin
                } else {
                    i += 1;
                    let value = args
                        .get(i)
                        .ok_or_else(|| tr(lang, "cli.optionMissingValue").replace("{opt}", arg))?;
                    Message::Flag(value)
                });
                i += 1;
            }
            "--whats-next" => {
                whats_next = true;
                i += 1;
            }
            "--handoff-prompt" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| tr(lang, "cli.optionMissingValue").replace("{opt}", arg))?;
                if value.trim().is_empty() || value.contains('\0') {
                    return Err(tr(lang, "cli.handoffEmptyValue").replace("{opt}", arg));
                }
                handoff_prompt = Some(value.clone());
                i += 2;
            }
            a if a.starts_with("--handoff-prompt=") => {
                let value = &a["--handoff-prompt=".len()..];
                if value.trim().is_empty() || value.contains('\0') {
                    return Err(
                        tr(lang, "cli.handoffEmptyValue").replace("{opt}", "--handoff-prompt")
                    );
                }
                handoff_prompt = Some(value.to_string());
                i += 1;
            }
            "--handoff-cmd" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| tr(lang, "cli.optionMissingValue").replace("{opt}", arg))?;
                if value.trim().is_empty() || value.contains('\0') {
                    return Err(tr(lang, "cli.handoffEmptyValue").replace("{opt}", arg));
                }
                handoff_cmd = Some(value.clone());
                i += 2;
            }
            a if a.starts_with("--handoff-cmd=") => {
                let value = &a["--handoff-cmd=".len()..];
                if value.trim().is_empty() || value.contains('\0') {
                    return Err(
                        tr(lang, "cli.handoffEmptyValue").replace("{opt}", "--handoff-cmd")
                    );
                }
                handoff_cmd = Some(value.to_string());
                i += 1;
            }
            // `--async` is the old name of `--no-reply`: still understood, no longer shown anywhere.
            "--no-reply" | "--async" => {
                if !notes {
                    return Err(tr(lang, "cli.noReplyDisabled").to_string());
                }
                is_async = true;
                i += 1;
            }
            "--escalate" => {
                if let Some(value) = args.get(i + 1).filter(|s| !s.starts_with('-')) {
                    escalation_reason = Some(value.trim().to_string());
                    i += 2;
                } else {
                    escalate = true;
                    i += 1;
                }
            }
            a if a.starts_with("--escalate=") => {
                escalation_reason = Some(a["--escalate=".len()..].trim().to_string());
                i += 1;
            }
            a if a.starts_with('-') => {
                return Err(tr(lang, "cli.unknownOptionColon").replace("{opt}", a));
            }
            _ => {
                // 位置参数：仅允许作为第一个 token（Message），且需在任何 -q 之前。
                if seen_question_flag || matches!(message, Some(Message::Positional(_))) {
                    return Err(tr(lang, "cli.positionalOnlyMessage").replace("{arg}", arg));
                }
                if message.is_some() {
                    return Err(tr(lang, "cli.messageConflict").to_string());
                }
                message = Some(Message::Positional(arg));
                i += 1;
            }
        }
    }

    if is_async {
        let conflicts = [
            (seen_question_flag, "-q"),
            (!lead_options.is_empty(), "-o"),
            (select_only, "--select-only"),
            (single, "--single"),
            (output_explicit, "--output"),
            (whats_next, "--whats-next"),
            (handoff_prompt.is_some(), "--handoff-prompt"),
            (handoff_cmd.is_some(), "--handoff-cmd"),
            (escalate || escalation_reason.is_some(), "--escalate"),
        ];
        if let Some((_, opt)) = conflicts.into_iter().find(|(present, _)| *present) {
            return Err(tr(lang, "cli.asyncConflict").replace("{opt}", opt));
        }
    }
    if !whats_next {
        if handoff_prompt.is_some() {
            return Err(
                tr(lang, "cli.handoffRequiresWhatsNext").replace("{opt}", "--handoff-prompt")
            );
        }
        if handoff_cmd.is_some() {
            return Err(tr(lang, "cli.handoffRequiresWhatsNext").replace("{opt}", "--handoff-cmd"));
        }
    }
    crate::daemon::away::validate_escalation_reason(escalation_reason.as_deref(), lang)?;
    // A reason is the new request representation; only an unvalued legacy flag uses the bool.
    escalate &= escalation_reason.is_none();

    let mut message_text = match message {
        Some(Message::Positional(text) | Message::Flag(text)) => text.to_string(),
        Some(Message::Stdin) => read_stdin(),
        None => String::new(),
    };

    // whats-next fixes the question but accepts `-o`/`-o!` suggestions. Other question-shaping
    // flags remain incompatible (spec D2). Message may be empty, so skip ordinary normalization.
    if whats_next {
        let conflict = if seen_question_flag {
            Some("-q")
        } else if select_only {
            Some("--select-only")
        } else if single {
            Some("--single")
        } else if output_format != crate::models::OutputFormat::Text {
            Some("--output")
        } else {
            None
        };
        if let Some(opt) = conflict {
            return Err(tr(lang, "cli.whatsNextConflict").replace("{opt}", opt));
        }
        return Ok(AskArgs {
            message_text,
            message_files,
            questions: Vec::new(),
            select_only: false,
            single: false,
            output_format: crate::models::OutputFormat::Text,
            is_async: false,
            whats_next: true,
            whats_next_options: lead_options,
            whats_next_handoff: crate::models::WhatsNextHandoff::normalized(
                handoff_prompt,
                handoff_cmd,
            ),
            escalate,
            escalation_reason,
        });
    }

    // 有效性校验（归一化前）：至少有 Message 文本 / 一个 -q / 一个 -f；仅 -o 不算有效。
    if message_text.trim().is_empty() && questions.is_empty() && message_files.is_empty() {
        if escalation_reason.is_some() {
            return Err(tr(lang, "away.escalation.missingContent").to_string());
        }
        return Err(tr(lang, "cli.missingContent").to_string());
    }

    // 归一化：无 `-q` 时，第一个参数（含其前置 -o）提升为唯一问题，Message 文本清空。
    if !seen_question_flag && !is_async {
        questions.push(QuestionArgs {
            message: std::mem::take(&mut message_text),
            options: lead_options,
        });
    }

    // 严格模式要求每题都有选项（否则无从作答）。
    if select_only && questions.iter().any(|q| q.options.is_empty()) {
        return Err(tr(lang, "cli.selectOnlyNeedsOptions").to_string());
    }

    Ok(AskArgs {
        message_text,
        message_files,
        questions,
        select_only,
        single,
        output_format,
        is_async,
        whats_next: false,
        whats_next_options: Vec::new(),
        whats_next_handoff: None,
        escalate,
        escalation_reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::i18n::Lang;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_note_retains_its_content_as_the_message() {
        let positional = parse_ask(
            &v(&["--no-reply", "note", "-f", "proof.md"]),
            Lang::En,
            None,
            true,
        )
        .unwrap();
        let piped = parse_ask(
            &v(&["--stdin", "-f", "proof.md", "--no-reply"]),
            Lang::En,
            Some("note".into()),
            true,
        )
        .unwrap();
        assert_eq!(positional, piped);
        assert!(positional.is_async);
        assert_eq!(positional.message_text, "note");
        assert_eq!(positional.message_files, ["proof.md"]);
        assert!(positional.questions.is_empty());
        assert!(parse_ask(&v(&["--no-reply", "-f", "proof.md"]), Lang::En, None, true).is_ok());
        assert!(parse_ask(&v(&["--no-reply"]), Lang::En, None, true).is_err());
    }

    #[test]
    fn the_old_name_async_still_sends_the_same_note() {
        // docs/specs/ask-call-shapes.md D13: an Agent that learned `--async` keeps working.
        for args in [
            ["--async", "note", "-f", "proof.md"],
            ["note", "-f", "proof.md", "--async"],
        ] {
            let old = parse_ask(&v(&args), Lang::En, None, true).unwrap();
            let new = parse_ask(
                &v(&["--no-reply", "note", "-f", "proof.md"]),
                Lang::En,
                None,
                true,
            )
            .unwrap();
            assert_eq!(old, new);
            assert!(old.is_async);
        }
        // The conflicts it reports are the ones of `--no-reply`, in the new name.
        let error =
            parse_ask(&v(&["--async", "note", "-q", "Q?"]), Lang::En, None, true).unwrap_err();
        assert_eq!(
            error,
            crate::i18n::tr(Lang::En, "cli.asyncConflict").replace("{opt}", "-q")
        );
        assert!(error.contains("--no-reply"), "{error}");
        assert!(!error.contains("--async"), "{error}");
    }

    #[test]
    fn disabled_notes_explain_how_to_send_a_question_instead() {
        for lang in [Lang::En, Lang::Zh] {
            for flag in ["--no-reply", "--async"] {
                for args in [
                    v(&[flag, "note"]),
                    v(&["note", flag]),
                    v(&[flag, "-f", "proof.md"]),
                ] {
                    assert_eq!(
                        parse_ask(&args, lang, None, false).unwrap_err(),
                        crate::i18n::tr(lang, "cli.noReplyDisabled"),
                    );
                }
            }
        }
        // Everything else parses as before.
        let ask = parse_ask(&v(&["-q", "Continue?", "-o", "Yes"]), Lang::En, None, false).unwrap();
        assert!(!ask.is_async);
        assert_eq!(ask.questions.len(), 1);
    }

    #[test]
    fn no_reply_conflicts_cover_question_shaping_and_escalation_in_both_languages() {
        let conflicts: &[(&[&str], &str)] = &[
            (&["-q", "Question"], "-q"),
            (&["--option!", "Choice"], "-o"),
            (&["--select-only"], "--select-only"),
            (&["--single"], "--single"),
            (&["--output", "text"], "--output"),
            (&["--output", "json"], "--output"),
            (&["--whats-next"], "--whats-next"),
            (&["--escalate"], "--escalate"),
            (&["--escalate=blocked"], "--escalate"),
        ];
        for lang in [Lang::En, Lang::Zh] {
            for &(flags, option) in conflicts {
                let mut args = v(&["--no-reply", "note"]);
                args.extend(v(flags));
                assert_eq!(
                    parse_ask(&args, lang, None, true).unwrap_err(),
                    crate::i18n::tr(lang, "cli.asyncConflict").replace("{opt}", option),
                );
            }
        }
    }

    /// 普通选项（非推荐）。
    fn o(items: &[&str]) -> Vec<OptArg> {
        items
            .iter()
            .map(|s| OptArg {
                text: s.to_string(),
                recommended: false,
            })
            .collect()
    }

    // 解析逻辑与语言无关：测试统一用英文（源语言）。
    fn pa(args: &[String]) -> Result<AskArgs, String> {
        parse_ask(args, Lang::En, None, true)
    }

    // 带 stdin 内容（模拟命令行含 --stdin、内容已由 IO 层读好）。
    fn pas(args: &[String], stdin: &str) -> Result<AskArgs, String> {
        parse_ask(args, Lang::En, Some(stdin.to_string()), true)
    }

    #[test]
    fn positional_promoted_equals_q() {
        let a = pa(&v(&["X"])).unwrap();
        let b = pa(&v(&["-q", "X"])).unwrap();
        assert_eq!(a.message_text, "");
        assert_eq!(
            a.questions,
            vec![QuestionArgs {
                message: "X".into(),
                options: vec![]
            }]
        );
        assert_eq!(a.questions, b.questions);
        assert_eq!(b.message_text, "");
    }

    #[test]
    fn single_with_options_promoted() {
        let p = pa(&v(&["X", "-o", "A", "--option", "B"])).unwrap();
        assert_eq!(p.message_text, "");
        assert_eq!(
            p.questions,
            vec![QuestionArgs {
                message: "X".into(),
                options: o(&["A", "B"])
            }]
        );
    }

    #[test]
    fn recommended_option_promoted() {
        // -o! 标记推荐，归属规则与 -o 一致（无 -q 时归被提升的问题）。
        let p = pa(&v(&["X", "-o!", "A", "-o", "B"])).unwrap();
        assert_eq!(
            p.questions[0].options,
            vec![
                OptArg {
                    text: "A".into(),
                    recommended: true
                },
                OptArg {
                    text: "B".into(),
                    recommended: false
                },
            ]
        );
    }

    #[test]
    fn recommended_long_form_and_multiple() {
        // --option! 与 -o! 等价；一题允许多个推荐。
        let p = pa(&v(&[
            "M",
            "-q",
            "Q1",
            "--option!",
            "A",
            "-o!",
            "B",
            "-o",
            "C",
        ]))
        .unwrap();
        assert_eq!(
            p.questions[0].options,
            vec![
                OptArg {
                    text: "A".into(),
                    recommended: true
                },
                OptArg {
                    text: "B".into(),
                    recommended: true
                },
                OptArg {
                    text: "C".into(),
                    recommended: false
                },
            ]
        );
    }

    #[test]
    fn recommended_per_question_attribution() {
        let p = pa(&v(&["M", "-q", "Q1", "-o", "A", "-q", "Q2", "-o!", "B"])).unwrap();
        assert!(!p.questions[0].options[0].recommended);
        assert!(p.questions[1].options[0].recommended);
    }

    #[test]
    fn recommended_before_any_question_errors() {
        // 与 -o 一致：有 -q 时不得出现在第一个 -q 之前。
        assert!(pa(&v(&["M", "-o!", "A", "-q", "Q1"])).is_err());
    }

    #[test]
    fn recommended_requires_value() {
        assert!(pa(&v(&["msg", "-o!"])).is_err());
    }

    #[test]
    fn single_with_files_promoted() {
        let p = pa(&v(&["X", "-f", "f.png"])).unwrap();
        assert_eq!(p.message_text, "");
        assert_eq!(p.message_files, v(&["f.png"]));
        assert_eq!(
            p.questions,
            vec![QuestionArgs {
                message: "X".into(),
                options: vec![]
            }]
        );
    }

    #[test]
    fn multi_message_and_questions() {
        let p = pa(&v(&["M", "-q", "Q1", "-o", "A", "-q", "Q2", "-o", "B"])).unwrap();
        assert_eq!(p.message_text, "M");
        assert_eq!(p.questions.len(), 2);
        assert_eq!(
            p.questions[0],
            QuestionArgs {
                message: "Q1".into(),
                options: o(&["A"])
            }
        );
        assert_eq!(
            p.questions[1],
            QuestionArgs {
                message: "Q2".into(),
                options: o(&["B"])
            }
        );
    }

    #[test]
    fn file_after_q_belongs_to_message() {
        let p = pa(&v(&["M", "-q", "Q1", "-f", "x.png"])).unwrap();
        assert_eq!(p.message_text, "M");
        assert_eq!(p.message_files, v(&["x.png"]));
        assert_eq!(p.questions[0].options.len(), 0);
    }

    #[test]
    fn optional_message_questions_only() {
        let p = pa(&v(&["-q", "Q1", "-q", "Q2"])).unwrap();
        assert_eq!(p.message_text, "");
        assert_eq!(p.questions.len(), 2);
    }

    #[test]
    fn optional_message_file_only() {
        let p = pa(&v(&["-f", "x.png", "-q", "Q1"])).unwrap();
        assert_eq!(p.message_text, "");
        assert_eq!(p.message_files, v(&["x.png"]));
        assert_eq!(p.questions.len(), 1);
    }

    #[test]
    fn no_markdown_flag_is_rejected() {
        // `--no-markdown` 已移除：现作为未知选项被拒绝。
        assert!(pa(&v(&["M", "-q", "Q1", "--no-markdown"])).is_err());
    }

    #[test]
    fn option_before_any_question_errors() {
        assert!(pa(&v(&["M", "-o", "A", "-q", "Q1"])).is_err());
    }

    #[test]
    fn option_only_is_invalid() {
        assert!(pa(&v(&["-o", "A"])).is_err());
    }

    #[test]
    fn second_positional_errors() {
        assert_eq!(
            pa(&v(&["M", "extra"])).unwrap_err(),
            crate::i18n::tr(Lang::En, "cli.positionalOnlyMessage").replace("{arg}", "extra")
        );
        assert_eq!(
            pa(&v(&["-q", "Q1", "extra"])).unwrap_err(),
            crate::i18n::tr(Lang::En, "cli.positionalOnlyMessage").replace("{arg}", "extra")
        );
    }

    #[test]
    fn question_requires_value() {
        assert!(pa(&v(&["-q"])).is_err());
        assert!(pa(&v(&["M", "-q"])).is_err());
    }

    #[test]
    fn requires_some_content() {
        assert!(pa(&v(&[])).is_err());
    }

    #[test]
    fn requires_option_value() {
        assert!(pa(&v(&["msg", "-o"])).is_err());
    }

    #[test]
    fn requires_file_value() {
        assert!(pa(&v(&["msg", "-f"])).is_err());
    }

    #[test]
    fn rejects_unknown_flag() {
        assert!(pa(&v(&["msg", "--foo"])).is_err());
    }

    #[test]
    fn message_flags_share_text_across_questions_and_follow_normal_promotion() {
        for flag in ["-m", "--message"] {
            for args in [
                v(&[flag, "M", "-q", "Q", "-o", "A"]),
                v(&["-q", "Q", flag, "M", "-o", "A"]),
                v(&["-q", "Q", "-o", "A", flag, "M"]),
            ] {
                assert_eq!(
                    pa(&args).unwrap(),
                    pa(&v(&["M", "-q", "Q", "-o", "A"])).unwrap()
                );
            }
            assert_eq!(
                pa(&v(&["-o", "A", flag, "M"])).unwrap(),
                pa(&v(&["M", "-o", "A"])).unwrap()
            );
            for mode in ["--whats-next", "--no-reply"] {
                let parsed = pa(&v(&[mode, flag, "M"])).unwrap();
                assert_eq!(parsed.message_text, "M");
                assert!(parsed.questions.is_empty());
            }
        }
    }

    #[test]
    fn message_flags_require_a_value_and_an_exclusive_source_before_reading_stdin() {
        for lang in [Lang::En, Lang::Zh] {
            for flag in ["-m", "--message"] {
                assert_eq!(
                    parse_ask(&v(&[flag]), lang, None, true).unwrap_err(),
                    crate::i18n::tr(lang, "cli.optionMissingValue").replace("{opt}", flag)
                );
                let flag_like = parse_ask(&v(&[flag, "-q"]), lang, None, true).unwrap();
                assert_eq!(flag_like.questions[0].message, "-q");
                for args in [
                    v(&[flag, "M", "extra"]),
                    v(&["extra", flag, "M"]),
                    v(&[flag, "M", "--stdin"]),
                    v(&["--stdin", flag, "M"]),
                    v(&[flag, "M", "-m", "extra"]),
                    v(&[flag, "M", "--message", "extra"]),
                ] {
                    assert_eq!(
                        parse_ask_with_input(&args, lang, || panic!("unexpected stdin read"), true)
                            .unwrap_err(),
                        crate::i18n::tr(lang, "cli.messageConflict")
                    );
                }
            }
        }
    }

    #[test]
    fn stdin_is_shared_message_with_q() {
        let p = pas(&v(&["--stdin", "-q", "Q1"]), "MSG").unwrap();
        assert_eq!(p.message_text, "MSG");
        assert_eq!(
            p.questions,
            vec![QuestionArgs {
                message: "Q1".into(),
                options: vec![]
            }]
        );
    }

    #[test]
    fn stdin_promoted_without_q() {
        // 无 -q 时 stdin 内容提升为唯一问题，message_text 清空。
        let p = pas(&v(&["--stdin"]), "the only question body").unwrap();
        assert_eq!(p.message_text, "");
        assert_eq!(
            p.questions,
            vec![QuestionArgs {
                message: "the only question body".into(),
                options: vec![]
            }]
        );
    }

    #[test]
    fn stdin_position_is_free() {
        // --stdin 可出现在 -q 之后（具名标志，不要求在题前）。
        let p = pas(&v(&["-q", "Q1", "--stdin"]), "MSG").unwrap();
        assert_eq!(p.message_text, "MSG");
        assert_eq!(p.questions.len(), 1);
    }

    #[test]
    fn stdin_conflicts_with_positional() {
        assert!(pas(&v(&["MSG", "--stdin"]), "X").is_err());
        assert!(pas(&v(&["--stdin", "MSG"]), "X").is_err());
    }

    #[test]
    fn stdin_empty_without_q_is_invalid() {
        assert!(pas(&v(&["--stdin"]), "   ").is_err());
        assert!(pas(&v(&["--stdin"]), "").is_err());
    }

    #[test]
    fn stdin_empty_with_q_is_ok() {
        let p = pas(&v(&["--stdin", "-q", "Q1"]), "").unwrap();
        assert_eq!(p.message_text, "");
        assert_eq!(p.questions.len(), 1);
    }

    #[test]
    fn defaults_for_new_flags() {
        let p = pa(&v(&["X"])).unwrap();
        assert!(!p.select_only);
        assert!(!p.single);
        assert_eq!(p.output_format, crate::models::OutputFormat::Text);
    }

    #[test]
    fn parses_select_only_single_and_output_json() {
        let p = pa(&v(&[
            "-q",
            "Q1",
            "-o",
            "A",
            "-o",
            "B",
            "--select-only",
            "--single",
            "--output",
            "json",
        ]))
        .unwrap();
        assert!(p.select_only);
        assert!(p.single);
        assert_eq!(p.output_format, crate::models::OutputFormat::Json);
    }

    #[test]
    fn flags_are_position_free() {
        // 全局开关位置自由（题前/题后均可）。
        let p = pa(&v(&[
            "--single",
            "M",
            "-q",
            "Q1",
            "-o",
            "A",
            "--select-only",
        ]))
        .unwrap();
        assert!(p.single);
        assert!(p.select_only);
    }

    #[test]
    fn output_text_explicit_ok() {
        let p = pa(&v(&["-q", "Q1", "--output", "text"])).unwrap();
        assert_eq!(p.output_format, crate::models::OutputFormat::Text);
    }

    #[test]
    fn output_invalid_value_errors() {
        assert!(pa(&v(&["-q", "Q1", "--output", "yaml"])).is_err());
    }

    #[test]
    fn output_requires_value() {
        assert!(pa(&v(&["-q", "Q1", "--output"])).is_err());
    }

    #[test]
    fn select_only_requires_every_question_has_options() {
        // 单题无选项 → 报错。
        assert!(pa(&v(&["-q", "Q1", "--select-only"])).is_err());
        // 多题其一无选项 → 报错。
        assert!(pa(&v(&["-q", "Q1", "-o", "A", "-q", "Q2", "--select-only"])).is_err());
    }

    #[test]
    fn select_only_with_options_ok() {
        let p = pa(&v(&[
            "-q",
            "Q1",
            "-o",
            "A",
            "-q",
            "Q2",
            "-o",
            "B",
            "--select-only",
        ]))
        .unwrap();
        assert!(p.select_only);
        assert_eq!(p.questions.len(), 2);
    }

    #[test]
    fn select_only_promoted_question_with_options_ok() {
        // 无 -q 时被提升的问题也需有选项。
        assert!(pa(&v(&["X", "--select-only"])).is_err());
        let p = pa(&v(&["X", "-o", "A", "--select-only"])).unwrap();
        assert!(p.select_only);
    }

    // ===== --whats-next（spec todo-whats-next D2）=====

    #[test]
    fn whats_next_bare_is_valid_without_content() {
        // Message 可空（完成报告可选）；问题由调用层生成，解析结果 questions 恒空。
        let p = pa(&v(&["--whats-next"])).unwrap();
        assert!(p.whats_next);
        assert_eq!(p.message_text, "");
        assert!(p.questions.is_empty());
        assert!(!p.single);
        assert!(!p.select_only);
        assert!(p.whats_next_options.is_empty());
    }

    #[test]
    fn whats_next_keeps_message_and_files() {
        // 位置参数 Message 不被提升为问题（与普通提问不同）。
        let p = pa(&v(&["--whats-next", "done report", "-f", "r.md"])).unwrap();
        assert!(p.whats_next);
        assert_eq!(p.message_text, "done report");
        assert_eq!(p.message_files, v(&["r.md"]));
        assert!(p.questions.is_empty());
    }

    #[test]
    fn whats_next_with_stdin_message() {
        let p = pas(&v(&["--whats-next", "--stdin"]), "report body").unwrap();
        assert!(p.whats_next);
        assert_eq!(p.message_text, "report body");
        assert!(p.questions.is_empty());
    }

    #[test]
    fn whats_next_accepts_suggested_options_and_rejects_other_question_flags() {
        assert!(pa(&v(&["--whats-next", "-q", "Q1"])).is_err());
        let p = pa(&v(&[
            "--whats-next",
            "M",
            "-o",
            "Write docs",
            "-o!",
            "Add tests",
        ]))
        .unwrap();
        assert_eq!(p.whats_next_options.len(), 2);
        assert_eq!(p.whats_next_options[0].text, "Write docs");
        assert!(!p.whats_next_options[0].recommended);
        assert_eq!(p.whats_next_options[1].text, "Add tests");
        assert!(p.whats_next_options[1].recommended);
        assert!(pa(&v(&["--whats-next", "--select-only"])).is_err());
        assert!(pa(&v(&["--whats-next", "--single"])).is_err());
        assert!(pa(&v(&["--whats-next", "--output", "json"])).is_err());
    }

    #[test]
    fn whats_next_flag_position_is_free() {
        let p = pa(&v(&["report", "--whats-next"])).unwrap();
        assert!(p.whats_next);
        assert_eq!(p.message_text, "report");
    }

    // ===== --escalate (docs/specs/special-replies.md D4) =====

    #[test]
    fn escalation_reasons_preserve_values_without_setting_the_legacy_flag() {
        for argv in [
            v(&["--escalate", "  需要真机操作  ", "-q", "Ready?"]),
            v(&["--escalate=  需要真机操作  ", "Ready?"]),
        ] {
            let p = pa(&argv).unwrap();
            assert_eq!(p.escalation_reason.as_deref(), Some("需要真机操作"));
            assert!(!p.escalate);
            assert_eq!(p.questions[0].message, "Ready?");
        }
        let p = pa(&v(&["--whats-next", "done", "--escalate=-reason"])).unwrap();
        assert_eq!(p.escalation_reason.as_deref(), Some("-reason"));
        assert_eq!(p.message_text, "done");
        assert!(p.whats_next);
        let p = pa(&v(&["Q", "--escalate="])).unwrap();
        assert_eq!(p.escalation_reason.as_deref(), Some(""));
        assert!(!p.escalate);
    }

    #[test]
    fn escalation_does_not_silently_drop_content_or_truncate_a_reason() {
        let error = pa(&v(&["--escalate", "old positional question"])).unwrap_err();
        assert!(error.contains("reason"));
        let max = crate::daemon::away::ESCALATION_REASON_MAX_CHARS;
        let reason = "问".repeat(max);
        assert!(pa(&["Q".into(), format!("--escalate={reason}")]).is_ok());
        let error = pa(&["Q".into(), format!("--escalate={reason}x")]).unwrap_err();
        assert!(error.contains(&max.to_string()));
    }

    #[test]
    fn escalate_flag_parses_for_asks_and_whats_next() {
        let p = pa(&v(&["Which one?"])).unwrap();
        assert!(!p.escalate);
        let p = pa(&v(&["Which one?", "--escalate"])).unwrap();
        assert!(p.escalate);
        assert_eq!(p.questions.len(), 1);
        // Free position, also with other flags and with -q questions.
        let p = pa(&v(&["--escalate", "-q", "Q1", "-o", "A"])).unwrap();
        assert!(p.escalate);
        assert_eq!(p.questions[0].message, "Q1");
        // whats-next keeps it as well.
        let p = pa(&v(&["--whats-next", "done", "--escalate"])).unwrap();
        assert!(p.whats_next);
        assert!(p.escalate);
        assert_eq!(p.message_text, "done");
        let p = pa(&v(&["--whats-next", "--escalate", "-o!", "Add tests"])).unwrap();
        assert!(p.escalate);
        assert_eq!(p.whats_next_options.len(), 1);
        // A bare flag with no content is still an error: there is nothing to ask.
        assert!(pa(&v(&["--escalate"])).is_err());
    }

    #[test]
    fn handoff_flags_parse_with_whats_next_and_reject_invalid_forms() {
        let p = pa(&v(&[
            "--whats-next",
            "Phase 1 done",
            "--handoff-prompt",
            "Continue Phase 2",
            "--handoff-cmd=codex exec next",
        ]))
        .unwrap();
        assert!(p.whats_next);
        assert_eq!(
            p.whats_next_handoff,
            Some(crate::models::WhatsNextHandoff {
                prompt: Some("Continue Phase 2".into()),
                cmd: Some("codex exec next".into()),
            })
        );

        let err = pa(&v(&["Q?", "--handoff-prompt", "Next"])).unwrap_err();
        assert!(err.contains("--whats-next"), "{err}");

        let err = pa(&v(&["--whats-next", "--handoff-cmd", "   "])).unwrap_err();
        assert!(err.contains("--handoff-cmd"), "{err}");

        let err = pa(&v(&["--whats-next", "--handoff-prompt= "])).unwrap_err();
        assert!(err.contains("--handoff-prompt"), "{err}");

        let err = pa(&v(&["--no-reply", "hi", "--handoff-cmd", "echo x"])).unwrap_err();
        assert!(err.contains("--handoff-cmd"), "{err}");
    }
}
