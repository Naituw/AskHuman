//! Linux desktop terminals and detached interactive sessions share one launcher.

use super::*;
use crate::development::routing::{scrub_external_command_env, TARGET_ENV};

const TERMINALS: [&str; 6] = [
    "x-terminal-emulator",
    "gnome-terminal",
    "konsole",
    "xfce4-terminal",
    "xterm",
    "tmux",
];

/// Only inspect the daemon's executable search path for a readiness check. Opening a terminal
/// also needs the login PATH for the Agent's interpreter, which can live in a version manager.
pub(super) fn resolve() -> Option<(&'static str, Command)> {
    let display = crate::display::linux_environment();
    let path = std::env::var_os("PATH")?;
    for name in TERMINALS {
        if name != "tmux" && display.is_empty() {
            continue;
        }
        let Some(program) = std::env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find(|program| is_executable(program))
        else {
            continue;
        };
        let mut command = Command::new(program);
        scrub_external_command_env(&mut command);
        command.env_remove("TMUX").env_remove("TMUX_PANE");
        if name != "tmux" {
            command
                .env_remove("DISPLAY")
                .env_remove("WAYLAND_DISPLAY")
                .envs(display);
            command.arg(match name {
                "gnome-terminal" => "--",
                "xfce4-terminal" => "-x",
                _ => "-e",
            });
        }
        return Some((name, command));
    }
    None
}

/// Pass these to the helper alone, even if the user's terminal server was already running.
fn helper_environment() -> impl Iterator<Item = String> {
    let script = format!("printf '\\n{PATH_MARKER}%s\\n' \"$PATH\"");
    let path = run_login_shell(&login_shell(), &script, RESOLVE_TIMEOUT)
        .ok()
        .and_then(|run| marked_line(&run.markers, PATH_MARKER))
        .filter(|path| !path.is_empty())
        .or_else(|| std::env::var("PATH").ok());
    [("PATH", path), (TARGET_ENV, std::env::var(TARGET_ENV).ok())]
        .into_iter()
        .filter_map(|(key, value)| value.map(|value| format!("{key}={value}")))
}

pub(crate) fn tmux_helper_env(command: &mut Command) {
    for assignment in helper_environment() {
        command.arg("-e").arg(assignment);
    }
}

fn tmux_session(command: &mut Command, socket: Option<String>, record: Option<&LaunchRecord>) {
    if let Some(socket) = socket {
        command.arg("-L").arg(socket);
    }
    let id = record.map_or_else(|| uuid::Uuid::new_v4().to_string(), |r| r.id.clone());
    command.args(["new-session", "-d", "-s", &format!("ah-{}", &id[..8])]);
    if let Some(record) = record {
        command.arg("-c").arg(&record.cwd);
        tmux_helper_env(command);
    }
    command.arg("--");
}

pub(super) fn open(record: Option<&LaunchRecord>) -> Result<&'static str> {
    let (name, mut command) = resolve().context("No graphical terminal or tmux is available")?;
    if name == "tmux" {
        tmux_session(&mut command, tmux_socket_name(), record);
    } else if record.is_some() {
        command.arg("/usr/bin/env").args(helper_environment());
    }
    if let Some(record) = record {
        command
            .arg(&record.askhuman_executable)
            .arg("__agent-launch")
            .arg(&record.id);
    } else {
        // A detached self-check must not leave an idle session on the user's server.
        let script = if name == "tmux" {
            "printf 'AskHuman Terminal test succeeded.\\n'"
        } else {
            "printf 'AskHuman Terminal test succeeded. Press Enter to close.\\n'; read -r reply"
        };
        command.args(["/bin/sh", "-c", script]);
    }
    command.stdin(Stdio::null()).stdout(Stdio::null());
    if name == "tmux" {
        let output = command.output().context("failed to start tmux")?;
        anyhow::ensure!(
            output.status.success(),
            "tmux rejected the launch: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    } else {
        command.stderr(Stdio::null());
        crate::daemon::spawn::spawn_and_reap(&mut command)?;
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::onboarding::testutil;
    use std::os::unix::{fs::PermissionsExt, net::UnixListener};

    fn tool(path: &Path, script: &str) {
        fs::write(path, script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn desktop_preference_requires_a_live_display_and_keeps_the_emulators_flags() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "desktop_preference_requires_a_live_display_and_keeps_the_emulators_flags",
            );
        }
        let home = testutil::throwaway_home();
        std::env::set_var("PATH", &home);
        std::env::set_var("DISPLAY", "");
        let socket = home.join("wayland-0");
        std::env::set_var("WAYLAND_DISPLAY", &socket);
        for name in TERMINALS {
            tool(&home.join(name), "#!/bin/sh\nprintf '%s' \"$1\"\n");
        }
        assert_eq!(resolve().unwrap().0, "tmux");
        let _listener = UnixListener::bind(socket).unwrap();
        for (name, flag) in [
            ("x-terminal-emulator", "-e"),
            ("gnome-terminal", "--"),
            ("konsole", "-e"),
            ("xfce4-terminal", "-x"),
            ("xterm", "-e"),
        ] {
            let (resolved, mut cmd) = resolve().unwrap();
            assert_eq!(resolved, name);
            assert_eq!(cmd.output().unwrap().stdout, flag.as_bytes());
            fs::remove_file(home.join(name)).unwrap();
        }
        assert_eq!(resolve().unwrap().0, "tmux");
        fs::remove_file(home.join("tmux")).unwrap();
        assert!(resolve().is_none());
    }

    #[test]
    fn detached_tmux_keeps_the_instance_and_login_path_on_the_helper_only() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "detached_tmux_keeps_the_instance_and_login_path_on_the_helper_only",
            );
        }
        let home = testutil::throwaway_home();
        let login_path = home.join("login bin");
        fs::create_dir(&login_path).unwrap();
        tool(
            &home.join("shell"),
            "#!/bin/sh\nprintf '__ASKHUMAN_PATH__%s\\n' \"$HOME/login bin\"\n",
        );
        tool(
            &home.join("tmux"),
            r#"#!/bin/sh
set -eu
[ -z "${TMUX-}${TMUX_PANE-}${ASKHUMAN_RESOLVED_TARGET_V1-}${ASKHUMAN_INTERNAL_LAUNCH_ENTRY-}" ]
[ "$PATH" = "$HOME" ]
printf '%s\n' "$@" > "$0.args"
if [ -e "$0.reject" ]; then echo 'session rejected' >&2; exit 1; fi
while [ "$1" != -- ]; do
  if [ "$1" = -e ]; then shift; export "$1"; fi
  shift
done
shift
exec "$@"
"#,
        );
        let helper = home.join("Ask Human");
        tool(&helper, "#!/usr/bin/env node\n");
        tool(&login_path.join("node"), "#!/bin/sh\nprintf '%s\\n' \"$@\" \"$ASKHUMAN_RESOLVED_TARGET_V1\" > \"$HOME/result\"\n");
        std::env::set_var("PATH", &home);
        std::env::set_var("SHELL", home.join("shell"));
        std::env::set_var("TMUX", "inherited");
        std::env::set_var("TMUX_PANE", "%1");
        std::env::set_var(crate::executable::INTERNAL_LAUNCH_ENTRY_ENV, "inherited");
        std::env::remove_var("DISPLAY");
        std::env::remove_var("WAYLAND_DISPLAY");

        let mut record = LaunchRecord::new(
            LaunchSource {
                channel: "ios".into(),
                target: "phone".into(),
            },
            &home.join("work space"),
            AgentKind::Codex,
            LaunchPermission::AgentDefault,
            "private task",
            LaunchMode::New,
            "/example/codex".into(),
        )
        .unwrap();
        record.askhuman_executable = helper.display().to_string();
        let target = std::env::var(TARGET_ENV).unwrap();
        let socket = tmux_socket_name().unwrap();
        assert!(socket.starts_with("askhuman-"));
        assert_eq!(open(Some(&record)).unwrap(), "tmux");
        let args = fs::read_to_string(home.join("tmux.args")).unwrap();
        assert_eq!(
            args.lines().collect::<Vec<_>>(),
            [
                "-L",
                &socket,
                "new-session",
                "-d",
                "-s",
                &format!("ah-{}", &record.id[..8]),
                "-c",
                &record.cwd,
                "-e",
                &format!("PATH={}", login_path.display()),
                "-e",
                &format!("{TARGET_ENV}={target}"),
                "--",
                &record.askhuman_executable,
                "__agent-launch",
                &record.id,
            ]
        );
        assert_eq!(
            fs::read_to_string(home.join("result")).unwrap(),
            format!(
                "{}\n__agent-launch\n{}\n{target}\n",
                helper.display(),
                record.id
            )
        );

        let _dev = crate::development::testkit::pin_project_dev_target(&home.join("worktree"));
        assert_ne!(tmux_socket_name().unwrap(), socket);
        assert_eq!(open(None).unwrap(), "tmux");
        let args = fs::read_to_string(home.join("tmux.args")).unwrap();
        assert!(args.starts_with(&format!(
            "-L\n{}\nnew-session\n",
            tmux_socket_name().unwrap()
        )));
        assert!(!args.contains("__agent-launch"));
        fs::write(home.join("tmux.reject"), b"").unwrap();
        assert!(open(None)
            .unwrap_err()
            .to_string()
            .contains("session rejected"));
    }

    #[test]
    fn system_launch_uses_the_default_server() {
        let mut command = Command::new("tmux");
        tmux_session(&mut command, None, None);
        assert_eq!(command.get_args().next().unwrap(), "new-session");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn rex_terminal_routes_availability_open_and_test_without_tmux_or_display() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "rex_terminal_routes_availability_open_and_test_without_tmux_or_display",
            );
        }
        let home = testutil::throwaway_home();
        let bin = home.join("bin");
        fs::create_dir_all(&bin).unwrap();
        std::env::set_var("PATH", &bin);
        std::env::remove_var("DISPLAY");
        std::env::remove_var("WAYLAND_DISPLAY");

        assert!(!terminal_available_for(
            crate::config::AgentTaskTerminal::Rex
        ));

        let log = home.join("rex.log");
        tool(
            &bin.join("rex"),
            &format!(
                r#"#!/bin/sh
set -eu
printf '%s\n' "$*" >> '{}'
if [ "$1" = "session" ] && [ "$2" = "ls" ]; then
  printf '{{"sessions":[]}}'
  exit 0
fi
if [ "$1" = "session" ] && [ "$2" = "new" ]; then
  printf '{{"session_id":"session:fake","initial_windows":[{{"window_id":"window:fake","block_ids":["block:fake"]}}]}}'
  exit 0
fi
if [ "$1" = "client" ] && [ "$2" = "ls" ]; then
  printf '{{"clients":[]}}'
  exit 0
fi
exit 0
"#,
                log.display()
            ),
        );
        // Ensure tmux is NOT present in PATH; Rex must work standalone.
        assert!(!terminal_available_for(
            crate::config::AgentTaskTerminal::System
        ));
        assert!(terminal_available_for(
            crate::config::AgentTaskTerminal::Rex
        ));

        let mut cfg = crate::config::AppConfig::default();
        cfg.agent_tasks.terminal = crate::config::AgentTaskTerminal::Rex;
        cfg.agent_tasks.rex_session_mode = crate::config::RexSessionMode::PerTask;
        cfg.save_to(&paths::config_file()).unwrap();
        assert!(terminal_available());

        let record = LaunchRecord::new(
            LaunchSource {
                channel: "ios".into(),
                target: "phone".into(),
            },
            &home,
            AgentKind::Codex,
            LaunchPermission::AgentDefault,
            "linux rex remote task",
            LaunchMode::New,
            "/example/codex".into(),
        )
        .unwrap();
        assert_eq!(open_terminal_named(&record).unwrap(), "Rex");
        let calls = fs::read_to_string(&log).unwrap();
        assert!(calls.contains("session new"), "calls: {calls}");
        assert!(calls.contains("__agent-launch"), "calls: {calls}");

        fs::write(&log, b"").unwrap();
        test_terminal().unwrap();
        let test_calls = fs::read_to_string(&log).unwrap();
        assert!(test_calls.contains("session new"), "calls: {test_calls}");
        assert!(
            test_calls.contains("AskHuman Rex terminal test succeeded"),
            "calls: {test_calls}"
        );
    }
}
