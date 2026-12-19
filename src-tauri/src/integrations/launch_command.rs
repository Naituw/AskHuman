//! Custom launch commands are data. Only a bare program name needs a PATH lookup.
//! The environment and arguments go straight to the child process.

use super::agent_launch::{self, is_executable, is_windows_launchable, LAUNCH_ID_ENV};
use crate::development::{retired_env, routing::TARGET_ENV};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandPlatform {
    Unix,
    Windows,
}

impl CommandPlatform {
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Unix
        }
    }

    fn is_path(self, program: &str) -> bool {
        program.contains('/')
            || (self == Self::Windows
                && (program.contains('\\')
                    || matches!(program.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic())))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedLaunchCommand {
    pub env: BTreeMap<String, String>,
    pub program: String,
    pub prefix_args: Vec<String>,
}

#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum LaunchCommandError {
    #[error("Enter a single line without NUL characters.")]
    Multiline,
    #[error("Close the quoted argument.")]
    UnclosedQuote,
    #[error("Shell operators are unsupported. Use a wrapper script for shell commands.")]
    ShellSyntax,
    #[error("Enter an executable after any environment assignments.")]
    MissingExecutable,
    #[error("AskHuman reserves the environment variable {0}.")]
    ReservedEnv(String),
    #[error("Executable not found: {0}")]
    ExecutableNotFound(String),
    #[error("Cannot launch this file as an executable: {0}")]
    NotExecutable(String),
    #[error("A .ps1 launch requires PowerShell. Install pwsh or Windows PowerShell.")]
    PowerShellUnavailable,
}

impl LaunchCommandError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Multiline => "multiline",
            Self::UnclosedQuote => "unclosedQuote",
            Self::ShellSyntax => "shellSyntax",
            Self::MissingExecutable => "missingExecutable",
            Self::ReservedEnv(_) => "reservedEnv",
            Self::ExecutableNotFound(_) => "executableNotFound",
            Self::NotExecutable(_) => "notExecutable",
            Self::PowerShellUnavailable => "powershellUnavailable",
        }
    }

    fn detail(&self) -> Option<&str> {
        match self {
            Self::ExecutableNotFound(target)
            | Self::NotExecutable(target)
            | Self::ReservedEnv(target) => Some(target),
            _ => None,
        }
    }
}

pub(super) fn check_env_key(key: &str) -> Result<(), LaunchCommandError> {
    if [LAUNCH_ID_ENV, TARGET_ENV]
        .into_iter()
        .chain(retired_env::RETIRED)
        .any(|name| name.eq_ignore_ascii_case(key))
    {
        return Err(LaunchCommandError::ReservedEnv(key.into()));
    }
    Ok(())
}

fn assignment(token: &str) -> Option<(&str, &str)> {
    let (key, value) = token.split_once('=')?;
    let mut bytes = key.bytes();
    let first = bytes.next()?;
    ((first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    .then_some((key, value))
}

fn tokenize(input: &str, platform: CommandPlatform) -> Result<Vec<String>, LaunchCommandError> {
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut started = false; // Empty quotes still form an argument.
    let mut quote = None;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if quote.is_none() && ch.is_whitespace() {
            if started {
                tokens.push(std::mem::take(&mut token));
                started = false;
            }
            continue;
        }
        started = true;
        if quote == Some(ch) {
            quote = None;
        } else if ch == '\\' && platform == CommandPlatform::Unix && quote != Some('\'') {
            let next = chars.next().ok_or(LaunchCommandError::ShellSyntax)?;
            if quote == Some('"') && !matches!(next, '"' | '\\' | '$' | '`') {
                token.push('\\');
            }
            token.push(next);
        } else if quote.is_some() {
            token.push(ch);
        } else if matches!(ch, '\'' | '"') {
            quote = Some(ch);
        } else if matches!(ch, '|' | ';' | '&' | '>' | '<' | '`')
            || (ch == '$' && chars.peek() == Some(&'('))
        {
            return Err(LaunchCommandError::ShellSyntax);
        } else {
            token.push(ch);
        }
    }
    if quote.is_some() {
        return Err(LaunchCommandError::UnclosedQuote);
    }
    if started {
        tokens.push(token);
    }
    Ok(tokens)
}

pub fn parse_launch_command(
    raw: &str,
    platform: CommandPlatform,
    home: &Path,
) -> Result<Option<ParsedLaunchCommand>, LaunchCommandError> {
    if raw.contains(['\0', '\r', '\n']) {
        return Err(LaunchCommandError::Multiline);
    }
    let mut input = raw.trim();
    if input.is_empty() {
        return Ok(None);
    }
    if platform == CommandPlatform::Windows && (input.starts_with("& ") || input.starts_with("&\t"))
    {
        input = &input[1..];
    }
    let mut tokens = tokenize(input, platform)?.into_iter();
    let mut env = BTreeMap::<String, String>::new();
    let program = loop {
        let token = tokens.next().ok_or(LaunchCommandError::MissingExecutable)?;
        let Some((key, value)) = assignment(&token) else {
            if token.is_empty() {
                return Err(LaunchCommandError::MissingExecutable);
            }
            break token;
        };
        check_env_key(key)?;
        if platform == CommandPlatform::Windows {
            env.retain(|name, _| !name.eq_ignore_ascii_case(key));
        }
        env.insert(key.to_owned(), value.to_owned());
    };
    let program = if program.starts_with("~/")
        || (platform == CommandPlatform::Windows && program.starts_with("~\\"))
    {
        let home = home.to_string_lossy();
        format!("{}{}", home.trim_end_matches(['/', '\\']), &program[1..])
    } else {
        program
    };
    Ok(Some(ParsedLaunchCommand {
        env,
        program,
        prefix_args: tokens.collect(),
    }))
}

pub fn is_windows_ps1(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ps1"))
}

fn windows_path_candidates_in(
    name: &str,
    path: &std::ffi::OsStr,
    pathext: Option<&str>,
) -> Vec<PathBuf> {
    let has_ext = Path::new(name).extension().is_some();
    let extensions: Vec<&str> = if has_ext {
        Vec::new()
    } else {
        pathext
            .unwrap_or(".COM;.EXE;.BAT;.CMD")
            .split(';')
            .map(str::trim)
            .filter(|ext| ext.starts_with('.') && ext.len() > 1)
            .collect()
    };
    let mut found = Vec::new();
    for dir in std::env::split_paths(path).filter(|dir| dir.is_absolute()) {
        if has_ext {
            let candidate = dir.join(name);
            if candidate.is_file() {
                found.push(candidate);
            }
        } else {
            let exact = dir.join(name);
            if exact.is_file() {
                found.push(exact);
            }
            for ext in &extensions {
                let candidate = dir.join(format!("{name}{ext}"));
                if candidate.is_file() {
                    found.push(candidate);
                }
            }
        }
    }
    found
}

fn where_paths(name: &str) -> Vec<PathBuf> {
    let Some(path) = std::env::var_os("PATH") else {
        return Vec::new();
    };
    let pathext = std::env::var("PATHEXT").ok();
    windows_path_candidates_in(name, &path, pathext.as_deref())
}

// npm may install an extensionless POSIX shim ahead of the Windows launcher.
fn windows_executable(paths: &[PathBuf]) -> Option<PathBuf> {
    paths
        .iter()
        .filter(|path| is_windows_launchable(path))
        .filter_map(|path| path.canonicalize().ok())
        .find(|path| is_windows_launchable(path))
}

#[cfg(windows)]
pub(super) fn where_windows_executable(name: &str) -> Option<PathBuf> {
    windows_executable(&where_paths(name))
}

// Unlike where.exe, host discovery must never implicitly search the workspace.
pub(super) fn windows_host_on_path(name: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|candidate| is_windows_launchable(candidate))
}

fn windows_custom_program(name: &str, lookup: impl Fn(&str) -> Vec<PathBuf>) -> Option<PathBuf> {
    let paths = lookup(name);
    let explicit = is_windows_ps1(Path::new(name));
    if !explicit {
        if let Some(path) = windows_executable(&paths) {
            return Some(path);
        }
    }
    let script = |paths: Vec<PathBuf>| {
        paths
            .into_iter()
            .filter(|path| is_windows_ps1(path))
            .filter_map(|path| path.canonicalize().ok())
            .find(|path| path.is_file() && is_windows_ps1(path))
    };
    script(paths).or_else(|| {
        // .ps1 is often absent from PATHEXT, so ask for it explicitly.
        if explicit {
            None
        } else {
            script(lookup(&format!("{name}.ps1")))
        }
    })
}

pub(super) fn select_windows_powershell_in(
    pwsh: Option<&Path>,
    system_root: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(path) = pwsh.filter(|path| path.is_absolute() && is_windows_launchable(path)) {
        return Some(path.to_owned());
    }
    let powershell = system_root
        .filter(|root| root.is_absolute())?
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    is_windows_launchable(&powershell).then_some(powershell)
}

pub fn resolve_windows_powershell() -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let root = std::env::var_os("SystemRoot").map(PathBuf::from);
    resolve_windows_powershell_in(&path, root.as_deref())
}

fn resolve_windows_powershell_in(path: &std::ffi::OsStr, root: Option<&Path>) -> Option<PathBuf> {
    let pwsh = windows_host_on_path("pwsh.exe", path);
    select_windows_powershell_in(pwsh.as_deref(), root)
        .or_else(|| windows_host_on_path("powershell.exe", path))?
        .canonicalize()
        .ok()
        .filter(|host| is_windows_launchable(host))
}

#[derive(Clone, Debug)]
pub struct ResolvedLaunchCommand {
    pub executable: String,
    pub via_powershell: bool,
    pub powershell_executable: Option<String>,
    pub prefix_args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

fn resolve_in(
    parsed: ParsedLaunchCommand,
    platform: CommandPlatform,
    lookup: impl FnOnce(&str) -> Option<PathBuf>,
    powershell: impl FnOnce() -> Option<PathBuf>,
) -> Result<ResolvedLaunchCommand, LaunchCommandError> {
    let ParsedLaunchCommand {
        program,
        prefix_args,
        env,
    } = parsed;
    let path = if platform.is_path(&program) {
        Path::new(&program).canonicalize().ok()
    } else {
        lookup(&program)
    }
    .ok_or_else(|| LaunchCommandError::ExecutableNotFound(program.clone()))?;
    let via_powershell = platform == CommandPlatform::Windows && is_windows_ps1(&path);
    let launchable = match platform {
        CommandPlatform::Unix => is_executable(&path),
        CommandPlatform::Windows if via_powershell => path.is_file(),
        CommandPlatform::Windows => is_windows_launchable(&path),
    };
    if !launchable {
        return Err(LaunchCommandError::NotExecutable(program));
    }
    let powershell_executable = if via_powershell {
        let host = powershell().ok_or(LaunchCommandError::PowerShellUnavailable)?;
        Some(host.to_string_lossy().into_owned())
    } else {
        None
    };
    Ok(ResolvedLaunchCommand {
        executable: path.to_string_lossy().into_owned(),
        via_powershell,
        powershell_executable,
        prefix_args,
        env,
    })
}

pub fn resolve_custom_command(
    raw: &str,
) -> Result<Option<ResolvedLaunchCommand>, LaunchCommandError> {
    let platform = CommandPlatform::current();
    let Some(parsed) = parse_launch_command(raw, platform, &crate::paths::home())? else {
        return Ok(None);
    };
    resolve_in(
        parsed,
        platform,
        |name| match platform {
            CommandPlatform::Unix => agent_launch::lookup_program(name),
            CommandPlatform::Windows => windows_custom_program(name, where_paths),
        },
        resolve_windows_powershell,
    )
    .map(Some)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchCommandInspectResult {
    pub empty: bool,
    pub valid: bool,
    pub executable: Option<String>,
    pub via_powershell: bool,
    pub prefix_args: Vec<String>,
    pub env_keys: Vec<String>,
    pub error: Option<String>,
    pub error_code: Option<String>,
    pub error_detail: Option<String>,
}

pub fn inspect(raw: &str) -> LaunchCommandInspectResult {
    let result = resolve_custom_command(raw);
    let error = result.as_ref().err();
    let resolved = result.as_ref().ok().and_then(Option::as_ref);
    LaunchCommandInspectResult {
        empty: matches!(result, Ok(None)),
        valid: result.is_ok(),
        executable: resolved.map(|cmd| cmd.executable.clone()),
        via_powershell: resolved.is_some_and(|cmd| cmd.via_powershell),
        prefix_args: resolved
            .map(|cmd| cmd.prefix_args.clone())
            .unwrap_or_default(),
        env_keys: resolved
            .map(|cmd| cmd.env.keys().cloned().collect())
            .unwrap_or_default(),
        error: error.map(ToString::to_string),
        error_code: error.map(|error| error.code().to_owned()),
        error_detail: error
            .and_then(LaunchCommandError::detail)
            .map(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use super::CommandPlatform::{Unix, Windows};
    use super::*;
    use std::fs;

    fn parse(raw: &str, platform: CommandPlatform) -> ParsedLaunchCommand {
        let home = if platform == Unix {
            "/Users/me"
        } else {
            r"C:\Users\me"
        };
        parse_launch_command(raw, platform, Path::new(home))
            .unwrap()
            .unwrap()
    }

    #[test]
    fn windows_env_assignments_keep_the_last_spelling_and_value() {
        let raw = "Path=first PATH=second cli";
        assert_eq!(
            parse(raw, Windows).env,
            BTreeMap::from([("PATH".into(), "second".into())])
        );
        assert_eq!(parse(raw, Unix).env.len(), 2);
    }

    #[test]
    fn inspect_error_detail_only_contains_the_target_or_key() {
        let reserved =
            serde_json::to_value(inspect(&format!("{LAUNCH_ID_ENV}=hidden cli"))).unwrap();
        assert_eq!(reserved["errorDetail"], LAUNCH_ID_ENV);
        assert!(!reserved.to_string().contains("hidden"));
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing").to_string_lossy().into_owned();
        assert_eq!(
            inspect(&format!("A=hidden '{missing}'")).error_detail,
            Some(missing)
        );
        let directory = dir.path().to_string_lossy();
        assert_eq!(
            inspect(&format!("'{directory}'")).error_detail.as_deref(),
            Some(directory.as_ref())
        );
        assert!(inspect("'").error_detail.is_none());
        assert!(inspect("").error_detail.is_none());
    }

    #[test]
    fn unix_preserves_literal_arguments_and_only_consumes_leading_assignments() {
        let cmd = parse(
            r#"  _A2=one\ two B='a=b' C= B=last ~/bin/my\ cli --arg="a b" '' 'a\b' "\x\"\\\$\`" \| A=after  "#,
            Unix,
        );
        assert_eq!(cmd.program, "/Users/me/bin/my cli");
        assert_eq!(
            cmd.env,
            BTreeMap::from([
                ("_A2".into(), "one two".into()),
                ("B".into(), "last".into()),
                ("C".into(), String::new())
            ])
        );
        assert_eq!(
            cmd.prefix_args,
            ["--arg=a b", "", r"a\b", "\\x\"\\$`", "|", "A=after"]
        );
        for name in ["1A=1", "A-B=1", "文=1", "=1"] {
            assert_eq!(parse(name, Unix).program, name);
        }
    }

    #[test]
    fn windows_keeps_backslashes_and_accepts_the_call_operator() {
        let cmd = parse(
            r#"& "C:\Program Files\App\agy.exe" 'C:\space here\' C:\bin\"#,
            Windows,
        );
        assert_eq!(cmd.program, r"C:\Program Files\App\agy.exe");
        assert_eq!(cmd.prefix_args, [r"C:\space here\", r"C:\bin\"]);
        assert_eq!(
            parse("&\tC:\\Users\\me\\my-agy.ps1", Windows).program,
            r"C:\Users\me\my-agy.ps1"
        );
        assert_eq!(
            parse(r"~\my-agy.ps1", Windows).program,
            r"C:\Users\me\my-agy.ps1"
        );
        assert_eq!(parse("~/bin/app", Windows).program, r"C:\Users\me/bin/app");
        for path in [r"C:app", r".\app", r"\\host\app", "./app"] {
            assert!(Windows.is_path(path));
        }
        assert!(!Unix.is_path(r"C:\bin"));
        assert!(!Windows.is_path("app.exe"));
    }

    #[test]
    fn syntax_errors_have_stable_codes_and_reservations_ignore_case() {
        for platform in [Unix, Windows] {
            let parse = |raw: &str| parse_launch_command(raw, platform, Path::new("."));
            assert_eq!(parse(" \t "), Ok(None));
            for (input, code) in [
                ("x\0", "multiline"),
                ("\rx", "multiline"),
                ("x\n", "multiline"),
                ("x '", "unclosedQuote"),
                ("x \"", "unclosedQuote"),
                ("A=a B=b", "missingExecutable"),
                ("''", "missingExecutable"),
                ("&x", "shellSyntax"),
            ] {
                assert_eq!(parse(input).unwrap_err().code(), code, "{input:?}");
            }
            for op in ["|", ";", "&", ">", "<", "`", "$("] {
                assert_eq!(parse(&format!("x{op}x")).unwrap_err().code(), "shellSyntax");
                let quoted = parse(&format!("x '{op}' \"{op}\"")).unwrap().unwrap();
                assert_eq!(quoted.prefix_args, [op, op]);
            }
            for key in [TARGET_ENV, LAUNCH_ID_ENV]
                .into_iter()
                .chain(retired_env::RETIRED)
            {
                let error = parse(&format!("{}=hidden x", key.to_ascii_lowercase())).unwrap_err();
                assert_eq!(error.code(), "reservedEnv");
                assert!(!error.to_string().contains("hidden"));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn inspection_checks_direct_paths_without_running_them_and_only_reports_keys() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("my cli");
        let link = dir.path().join("alias");
        let input = format!("Z=hidden A=local '{}' 'two words'", link.display());
        assert!(inspect("  ").empty && inspect("  ").valid);
        assert_eq!(
            inspect(&input).error_code.as_deref(),
            Some("executableNotFound")
        );
        fs::write(&path, "#!/bin/sh\ntouch \"$0.ran\"\n").unwrap();
        symlink(&path, &link).unwrap();
        assert_eq!(inspect(&input).error_code.as_deref(), Some("notExecutable"));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let result = inspect(&input);
        assert!(result.valid && !result.empty && !result.via_powershell);
        assert_eq!(
            result.executable.unwrap(),
            path.canonicalize().unwrap().to_string_lossy()
        );
        let json = serde_json::to_value(inspect(&input)).unwrap();
        assert_eq!(json["envKeys"], serde_json::json!(["A", "Z"]));
        assert_eq!(json["prefixArgs"], serde_json::json!(["two words"]));
        assert!(!json.to_string().contains("hidden"));
        assert!(!dir.path().join("my cli.ran").exists());
    }

    #[test]
    fn windows_where_prefers_native_launchers_then_searches_explicitly_for_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().canonicalize().unwrap();
        let shim = dir.join("my-cli");
        let script = dir.join("my-cli.Ps1");
        fs::write(&shim, "").unwrap();
        fs::write(&script, "").unwrap();
        for ext in ["exe", "COM", "cmd", "BAT"] {
            let native = shim.with_extension(ext);
            fs::write(&native, "").unwrap();
            let lookup = |_: &str| vec![shim.clone(), script.clone(), native.clone()];
            assert_eq!(
                windows_custom_program("my-cli", lookup),
                Some(native.clone())
            );
            assert_eq!(
                windows_custom_program("my-cli.ps1", lookup),
                Some(script.clone())
            );
        }
        assert_eq!(
            windows_custom_program("my-cli", |name| match name {
                "my-cli" => vec![shim.clone()],
                "my-cli.ps1" => vec![script.clone()],
                _ => unreachable!(),
            }),
            Some(script)
        );
    }

    #[test]
    #[cfg(unix)]
    fn powershell_search_ignores_a_workspace_host() {
        use crate::onboarding::testutil;
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "powershell_search_ignores_a_workspace_host",
            );
        }
        let workspace = testutil::throwaway_home();
        std::env::set_current_dir(&workspace).unwrap();
        fs::create_dir("bin").unwrap();
        fs::write("pwsh.exe", "").unwrap();
        fs::write("bin/powershell.exe", "").unwrap();
        let path = std::env::join_paths(["", ".", "bin"]).unwrap();
        assert_eq!(resolve_windows_powershell_in(&path, None), None);
        fs::write("cursor-agent.cmd", "").unwrap();
        assert_eq!(
            windows_executable(&windows_path_candidates_in("cursor-agent", &path, None)),
            None
        );
    }

    #[test]
    fn powershell_search_only_uses_absolute_path_entries_and_system_root() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let fallback = bin.join("powershell.exe");
        let builtin = dir
            .path()
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        let pwsh = bin.join("pwsh.exe");
        let path = std::env::join_paths([&bin]).unwrap();
        let resolve = || resolve_windows_powershell_in(&path, Some(dir.path()));
        assert_eq!(resolve(), None);
        fs::write(&fallback, "").unwrap();
        assert_eq!(resolve(), Some(fallback.canonicalize().unwrap()));
        fs::create_dir_all(builtin.parent().unwrap()).unwrap();
        fs::write(&builtin, "").unwrap();
        assert_eq!(resolve(), Some(builtin.canonicalize().unwrap()));
        fs::write(&pwsh, "").unwrap();
        assert_eq!(resolve(), Some(pwsh.canonicalize().unwrap()));
    }

    #[test]
    fn windows_script_paths_require_powershell_and_skip_command_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("my cli.PS1");
        let pwsh = dir.path().join("pwsh.exe");
        let builtin = dir
            .path()
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        let resolve = |path: &Path| {
            resolve_in(
                parse(&format!("\"{}\" --first", path.display()), Windows),
                Windows,
                |_| panic!("a direct path must not invoke where.exe"),
                || select_windows_powershell_in(Some(&pwsh), Some(dir.path())),
            )
        };
        fs::write(&script, "").unwrap();
        assert_eq!(
            resolve(&script).unwrap_err().code(),
            "powershellUnavailable"
        );
        fs::create_dir_all(builtin.parent().unwrap()).unwrap();
        fs::write(&builtin, "").unwrap();
        assert_eq!(
            select_windows_powershell_in(Some(&pwsh), Some(dir.path())),
            Some(builtin.clone())
        );
        let cmd = resolve(&script).unwrap();
        assert!(cmd.via_powershell);
        assert_eq!(cmd.powershell_executable.as_deref(), builtin.to_str());
        assert_eq!(cmd.prefix_args, ["--first"]);
        fs::write(&pwsh, "").unwrap();
        assert_eq!(
            select_windows_powershell_in(Some(&pwsh), Some(dir.path())),
            Some(pwsh.clone())
        );
        assert!(!resolve(&pwsh).unwrap().via_powershell);
        assert_eq!(resolve(dir.path()).unwrap_err().code(), "notExecutable");
    }
}
