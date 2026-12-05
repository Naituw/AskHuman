//! The top-level YAML fields used by skills and legacy commands.

#[derive(Default)]
pub(super) struct Header {
    pub name: Option<String>,
    pub description: Option<String>,
    pub user_invocable: Option<bool>,
    pub disable_slash_command: bool,
    pub disable_model_invocation: bool,
    pub always_apply: bool,
}

pub(super) fn parse(text: &str) -> (Header, &str) {
    let text = text.trim_start_matches('\u{feff}');
    let Some((fence, rest)) = text.split_once('\n') else {
        return (Header::default(), text);
    };
    if fence.trim_end() != "---" {
        return (Header::default(), text);
    }
    let mut offset = 0;
    let mut fields = Vec::new();
    for line in rest.split_inclusive('\n') {
        offset += line.len();
        let line = line.trim_end_matches(['\r', '\n']);
        if line.trim_end() == "---" {
            return (parse_fields(&fields), &rest[offset..]);
        }
        fields.push(line);
    }
    (Header::default(), "")
}

fn parse_fields(fields: &[&str]) -> Header {
    let mut result = Header::default();
    let mut lines = fields.iter().copied().peekable();
    while let Some(line) = lines.next() {
        if line.starts_with(char::is_whitespace) || line.starts_with('#') {
            continue;
        }
        let Some((key, raw)) = line.split_once(':') else {
            continue;
        };
        let raw = raw.trim();
        let indicator = unquoted(raw);
        let value = match indicator {
            ">" | ">-" | "|" | "|-" if key == "description" => {
                let mut block = Vec::new();
                while lines
                    .peek()
                    .is_some_and(|line| line.is_empty() || line.starts_with(char::is_whitespace))
                {
                    block.push(lines.next().unwrap());
                }
                let indent = block
                    .iter()
                    .filter(|line| !line.trim().is_empty())
                    .map(|line| line.len() - line.trim_start().len())
                    .min()
                    .unwrap_or_default();
                let mut value = String::new();
                for (index, line) in block.iter().enumerate() {
                    let line = line.get(indent..).unwrap_or_default();
                    if index > 0 {
                        let prev = block[index - 1];
                        let folded = indicator.starts_with('>')
                            && !prev.trim().is_empty()
                            && !line.trim().is_empty()
                            && !line.starts_with(char::is_whitespace)
                            && !prev
                                .get(indent..)
                                .unwrap_or_default()
                                .starts_with(char::is_whitespace);
                        value.push(if folded { ' ' } else { '\n' });
                    }
                    value.push_str(line);
                }
                value.truncate(value.trim_end_matches('\n').len());
                if !indicator.ends_with('-') && !value.is_empty() {
                    value.push('\n');
                }
                Some(value)
            }
            _ => scalar(raw),
        };
        let boolean = || match value.as_deref() {
            Some(value) if value.eq_ignore_ascii_case("true") => Some(true),
            Some(value) if value.eq_ignore_ascii_case("false") => Some(false),
            _ => None,
        };
        match key.trim_end() {
            "name" => result.name = value,
            "description" => result.description = value,
            "user-invocable" => result.user_invocable = boolean(),
            "disable-slash-command" => result.disable_slash_command = boolean() == Some(true),
            "disable-model-invocation" => result.disable_model_invocation = boolean() == Some(true),
            "alwaysApply" => result.always_apply = boolean() == Some(true),
            _ => {}
        }
    }
    result
}

fn unquoted(raw: &str) -> &str {
    for (index, ch) in raw.char_indices() {
        if ch == '#' && (index == 0 || raw[..index].ends_with(char::is_whitespace)) {
            return raw[..index].trim_end();
        }
    }
    raw
}

fn scalar(raw: &str) -> Option<String> {
    let mut chars = raw.char_indices();
    match chars.next()? {
        (_, '\'') => {
            let mut value = String::new();
            let mut chars = chars.peekable();
            while let Some((_, ch)) = chars.next() {
                if ch == '\'' && chars.next_if(|&(_, next)| next == '\'').is_none() {
                    return Some(value);
                }
                value.push(ch);
            }
            None
        }
        (_, '"') => {
            while let Some((index, ch)) = chars.next() {
                match ch {
                    '\\' => {
                        chars.next()?;
                    }
                    '"' => return serde_json::from_str(&raw[..=index]).ok(),
                    _ => {}
                }
            }
            None
        }
        _ => Some(unquoted(raw).to_owned()).filter(|value| !value.is_empty()),
    }
}
