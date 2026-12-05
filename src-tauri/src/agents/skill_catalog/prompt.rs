use super::{delivery_mode, AgentKind, LaunchTarget, SkillDeliveryMode, SkillEntry};
use crate::integrations::agent_launch::{task_with_attachment_separator, task_with_attachments};

pub fn compose_task_prompt(
    kind: AgentKind,
    route: LaunchTarget,
    skills: &[SkillEntry],
    user_body: &str,
    files: &[String],
    warnings: &[String],
) -> String {
    let Some((first, rest)) = skills.split_first() else {
        return task_with_attachments(user_body, files, warnings);
    };
    let user_body = if user_body.trim().is_empty() {
        ""
    } else {
        user_body
    };
    match delivery_mode(kind, route) {
        SkillDeliveryMode::NativeMulti => {
            let sigil = if kind == AgentKind::Codex { "$" } else { "/" };
            let mut prompt = skills
                .iter()
                .map(|skill| format!("{sigil}{}", skill.invoke_name))
                .collect::<Vec<_>>()
                .join(" ");
            if !user_body.is_empty() {
                prompt.push_str(if kind == AgentKind::Codex {
                    "\n\n"
                } else {
                    " "
                });
                prompt.push_str(user_body);
            }
            task_with_attachments(&prompt, files, warnings)
        }
        SkillDeliveryMode::FirstNativeRestGuided => {
            let sigil = if kind == AgentKind::Pi {
                "/skill:"
            } else {
                "/"
            };
            let mut prompt = format!("{sigil}{}", first.invoke_name);
            if !user_body.is_empty() {
                prompt.push(' ');
                prompt.push_str(user_body);
            }
            // Pi splits the native command at the first literal ASCII space.
            let separator = if user_body.is_empty() { " " } else { "\n\n" };
            let mut composed = task_with_attachment_separator(&prompt, files, warnings, separator);
            if !rest.is_empty() {
                if user_body.is_empty() && composed == prompt {
                    composed.push_str(&format!(" [{}]", guidance(rest, true)));
                } else {
                    composed.push_str(&format!("\n\n[{}]", guidance(rest, true)));
                }
            }
            composed
        }
        SkillDeliveryMode::GuidedAll => {
            let instruction = guidance(skills, false);
            if user_body.is_empty() {
                return task_with_attachments(&instruction, files, warnings);
            }
            let prompt = task_with_attachments(user_body, files, warnings);
            format!("{prompt}\n\n[{instruction}]")
        }
    }
}

/// Skill launches store the exact prompt, including the attachment block, in the record.
pub(crate) fn compose_terminal_task(
    kind: AgentKind,
    skills: &[SkillEntry],
    body: String,
    delivery: &mut crate::todo_attachments::TodoDelivery,
) -> String {
    if skills.is_empty() {
        return body;
    }
    compose_task_prompt(
        kind,
        LaunchTarget::Terminal,
        skills,
        &body,
        &std::mem::take(&mut delivery.files),
        &std::mem::take(&mut delivery.warnings),
    )
}

fn guidance(skills: &[SkillEntry], secondary: bool) -> String {
    let entries = skills
        .iter()
        .map(|skill| {
            let path = serde_json::Value::String(skill.path.to_string_lossy().into_owned());
            format!("{} ({path})", skill.name)
        })
        .collect::<Vec<_>>()
        .join(", ");
    let plural = if skills.len() == 1 { "" } else { "s" };
    let verb = if secondary { "Also read" } else { "Read" };
    format!("{verb} and follow skill{plural}: {entries}")
}

pub fn derive_clean_title(user_body: &str, skills: &[SkillEntry]) -> Option<String> {
    if skills.is_empty() {
        return None;
    }
    let title = user_body
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            skills
                .iter()
                .map(|skill| format!("/{}", skill.name))
                .collect::<Vec<_>>()
                .join(", ")
        });
    Some(title.chars().take(80).collect())
}
