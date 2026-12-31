use super::error;
use crate::agents::collab::ReplyQuestionAnswer;
use crate::models::{AskRequest, QuestionAnswer};
use serde_json::{json, Value};
use std::collections::HashSet;

pub(super) fn bare_option_label(text: &str) -> Option<&str> {
    [" · ", " — "]
        .into_iter()
        .filter_map(|sep| text.find(sep).map(|idx| &text[..idx]))
        .min_by_key(|prefix| prefix.len())
        .filter(|prefix| !prefix.trim().is_empty())
}

fn match_option<'a>(
    choices: &'a [crate::models::OptionItem],
    token: &str,
) -> Option<&'a crate::models::OptionItem> {
    if let Some(option) = token
        .parse::<usize>()
        .ok()
        .and_then(|i| i.checked_sub(1))
        .and_then(|i| choices.get(i))
    {
        return Some(option);
    }
    if let Some(option) = choices.iter().find(|o| o.text == token) {
        return Some(option);
    }
    let mut matches = choices
        .iter()
        .filter(|o| bare_option_label(&o.text) == Some(token));
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

pub(super) fn validated_answers(
    request: &AskRequest,
    ask_user_question: bool,
    options: Vec<String>,
    mut answers: Vec<ReplyQuestionAnswer>,
    message: Option<String>,
    files: Vec<String>,
) -> Result<Vec<QuestionAnswer>, Value> {
    let n = request.questions.len();
    if ask_user_question && n > 1 && answers.is_empty() {
        return Err(json!({
            "ok": false,
            "code": "invalidAnswerShape",
            "questionCount": n,
            "message": "Multi-question native prompts require structured answers covering every question.",
        }));
    }
    if n == 0
        || (!options.is_empty() && n != 1)
        || (!answers.is_empty() && (!options.is_empty() || message.is_some()))
    {
        return Err(error("invalidAnswerShape"));
    }
    let structured = !answers.is_empty();
    if !structured {
        answers.push(ReplyQuestionAnswer {
            question: 1,
            options,
            text: message,
        });
    }
    let mut result = vec![QuestionAnswer::default(); n];
    let mut seen = HashSet::new();
    for answer in answers {
        let number = answer.question;
        if number == 0 || number > n || !seen.insert(number) {
            return Err(
                json!({"ok":false,"code":"invalidQuestion","question":number,"questionCount":n}),
            );
        }
        let target = &mut result[number - 1];
        let choices = &request.questions[number - 1].predefined_options;
        let invalid = |code: &str| {
            json!({"ok":false,"code":code,"question":number,
            "validOptions":choices.iter().map(|o| &o.text).collect::<Vec<_>>()})
        };
        if request.single && answer.options.len() > 1 {
            return Err(invalid("singleChoiceRequired"));
        }
        for token in answer.options {
            let Some(option) = match_option(choices, &token) else {
                let mut err = invalid("invalidOption");
                err["option"] = token.into();
                return Err(err);
            };
            if !target.selected_options.contains(&option.text) {
                target.selected_options.push(option.text.clone());
            }
        }
        target.user_input = answer.text.filter(|s| !s.trim().is_empty());
    }
    result[0].files = files;
    if request.select_only {
        if let Some(i) = result.iter().position(|a| a.selected_options.is_empty()) {
            return Err(json!({"ok":false,"code":"selectionRequired","question":i+1,
                "validOptions":request.questions[i].predefined_options.iter().map(|o| &o.text).collect::<Vec<_>>()}));
        }
    }
    if structured && n > 1 {
        if let Some(i) = result
            .iter()
            .position(|a| a.selected_options.is_empty() && a.user_input.is_none())
        {
            return Err(json!({"ok":false,"code":"emptyAnswer","question":i+1}));
        }
    }
    if result
        .iter()
        .all(|a| a.selected_options.is_empty() && a.user_input.is_none() && a.files.is_empty())
    {
        return Err(error("emptyAnswer"));
    }
    Ok(result)
}
