//! A daemon can outlive its login session. Resolve display endpoints when a GUI is needed.

/// A terminal or tray can use only the graphical session of its own process.
pub(crate) fn local() -> bool {
    #[cfg(target_os = "macos")]
    {
        true
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
        let mut session = 0;
        // Session zero belongs to services. Interactive console and RDP sessions are nonzero.
        unsafe { ProcessIdToSessionId(std::process::id(), &mut session) != 0 && session != 0 }
    }
    #[cfg(target_os = "linux")]
    {
        !linux::local().is_empty()
    }
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    {
        ["DISPLAY", "WAYLAND_DISPLAY"]
            .iter()
            .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
    }
}

/// Whether the daemon can start a graphical child.
pub(crate) fn has_display() -> bool {
    #[cfg(target_os = "macos")]
    {
        !crate::daemon::spawn::is_macos_headless()
    }
    #[cfg(target_os = "linux")]
    {
        !linux::resolve().is_empty()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        local()
    }
}

#[cfg(target_os = "linux")]
pub(crate) use linux::apply;
#[cfg(any(target_os = "linux", all(test, unix)))]
pub(crate) use linux::resolve as linux_environment;

#[cfg(any(target_os = "linux", all(test, unix)))]
mod linux {
    use std::os::unix::fs::FileTypeExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const DISPLAYS: [&str; 2] = ["DISPLAY", "WAYLAND_DISPLAY"];
    type Environment = Vec<(&'static str, String)>;

    fn x11_socket(value: &str) -> Option<PathBuf> {
        let display = value
            .strip_prefix(':')
            .or_else(|| value.strip_prefix("unix:"))?;
        let number = display.split('.').next()?.parse::<u32>().ok()?;
        Some(PathBuf::from(format!("/tmp/.X11-unix/X{number}")))
    }

    fn endpoints(runtime: Option<&Path>, read: impl Fn(&str) -> Option<String>) -> Environment {
        DISPLAYS
            .into_iter()
            .filter_map(|name| {
                let value = read(name).filter(|value| !value.is_empty())?;
                let socket = if name == "DISPLAY" {
                    x11_socket(&value)?
                } else if Path::new(&value).is_absolute() {
                    PathBuf::from(&value)
                } else {
                    runtime?.join(&value)
                };
                socket
                    .metadata()
                    .is_ok_and(|m| m.file_type().is_socket())
                    .then_some((name, value))
            })
            .collect()
    }

    pub(super) fn local() -> Environment {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        endpoints(runtime.as_deref(), |name| std::env::var(name).ok())
    }

    // Read only the two display variables from the manager, never its entire environment into
    // the child. A daemon started before login does not inherit later imports.
    fn imported(settings: &str, runtime: Option<&Path>) -> Environment {
        endpoints(runtime, |name| {
            settings.lines().find_map(|line| {
                let (key, value) = line.split_once('=')?;
                (key == name).then(|| value.to_string())
            })
        })
    }

    pub(crate) fn resolve() -> Environment {
        let current = local();
        if !current.is_empty() || crate::dev_instance::is_dev_instance_context() {
            return current;
        }
        let mut command = Command::new("systemctl");
        crate::development::routing::scrub_external_command_env(&mut command);
        let output = command
            .args(["--user", "show-environment"])
            .env("SYSTEMD_BUS_TIMEOUT", "500ms")
            .output();
        let Ok(output) = output else { return current };
        if !output.status.success() {
            return current;
        }
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        imported(&String::from_utf8_lossy(&output.stdout), runtime.as_deref())
    }

    pub(crate) fn apply(command: &mut Command) {
        command
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .envs(resolve());
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::net::UnixListener;

        #[test]
        fn x11_uses_the_local_display_number_without_the_screen() {
            for value in [":7", ":7.1", "unix:7"] {
                assert_eq!(x11_socket(value).unwrap(), Path::new("/tmp/.X11-unix/X7"));
            }
            for value in ["", ":", "remote:7", ":not-a-number"] {
                assert!(x11_socket(value).is_none());
            }
        }

        #[test]
        fn only_advertised_wayland_sockets_reach_the_child() {
            let directory = tempfile::tempdir().unwrap();
            let runtime = Some(directory.path());
            let socket = directory.path().join("wayland-0");
            let _listener = UnixListener::bind(&socket).unwrap();
            std::fs::write(directory.path().join("file"), b"").unwrap();
            for value in ["", "missing", "file"] {
                assert!(
                    imported(&format!("DISPLAY=\nWAYLAND_DISPLAY={value}"), runtime).is_empty()
                );
            }
            assert_eq!(
                imported(
                    "PATH=ignored\nWAYLAND_DISPLAY=wayland-0\nOTHER=ignored",
                    runtime
                ),
                [("WAYLAND_DISPLAY", "wayland-0".to_string())]
            );
            assert_eq!(
                imported(&format!("WAYLAND_DISPLAY={}", socket.display()), None),
                [("WAYLAND_DISPLAY", socket.display().to_string())]
            );
        }

        #[test]
        fn an_isolated_instance_never_reads_the_manager() {
            use crate::onboarding::testutil;
            use std::os::unix::fs::PermissionsExt;
            if !testutil::in_child() {
                return testutil::run_in_child(
                    module_path!(),
                    "an_isolated_instance_never_reads_the_manager",
                );
            }
            let home = testutil::throwaway_home();
            let tool = home.join("systemctl");
            std::fs::write(&tool, "#!/bin/sh\n: > \"$0.called\"\n").unwrap();
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
            std::env::set_var("PATH", &home);
            std::env::set_var("DISPLAY", "");
            std::env::remove_var("WAYLAND_DISPLAY");
            let mut child = Command::new("gui");
            apply(&mut child);
            assert!(child.get_envs().all(|(_, value)| value.is_none()));
            assert!(!home.join("systemctl.called").exists());
        }
    }
}
