//! Linux daemon persistence. The public login-item entry points guard the instance before
//! reading the account's files or consulting either manager.

use super::{DaemonServiceStatus, PersistenceBackend};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{fs, io};

const UNIT: &str = "askhuman-daemon.service";

fn unit_path() -> PathBuf {
    crate::paths::integration_home()
        .join(".config/systemd/user")
        .join(UNIT)
}

pub(super) fn desktop_path() -> PathBuf {
    crate::paths::integration_home().join(".config/autostart/askhuman-daemon.desktop")
}

fn unit_contents(exe: &str) -> String {
    let exe = exe
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!(
        r#"[Unit]
Description=AskHuman Daemon

[Service]
Type=simple
ExecStart="{exe}" daemon run
Restart=on-failure
KillMode=process

[Install]
WantedBy=default.target
"#
    )
}

pub(super) fn desktop_contents(exe: &str) -> String {
    format!(
        r#"[Desktop Entry]
Type=Application
Name=AskHuman Daemon
Exec="{exe}" daemon start
X-GNOME-Autostart-enabled=true
NoDisplay=true
Terminal=false
"#
    )
}

fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    crate::development::routing::scrub_external_command_env(&mut command);
    command.env("SYSTEMD_BUS_TIMEOUT", "2s");
    command
}

fn systemctl(args: &[&str]) -> io::Result<String> {
    let output = command("systemctl").arg("--user").args(args).output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "systemctl --user {} ({}): {}",
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

pub(super) fn backend() -> PersistenceBackend {
    if systemctl(&["show", "--property=Version", "--value"]).is_ok() {
        PersistenceBackend::Systemd
    } else if crate::display::local() {
        PersistenceBackend::Autostart
    } else {
        PersistenceBackend::Unsupported
    }
}

fn enabled() -> io::Result<bool> {
    systemctl(&["show", UNIT, "--property=UnitFileState", "--value"]).map(|s| s == "enabled")
}

fn linger() -> Option<bool> {
    let uid = unsafe { libc::getuid() }.to_string();
    let output = command("loginctl")
        .args(["show-user", &uid, "-p", "Linger", "--value"])
        .output()
        .ok()?;
    match String::from_utf8_lossy(&output.stdout).trim() {
        "yes" if output.status.success() => Some(true),
        "no" if output.status.success() => Some(false),
        _ => None,
    }
}

impl PersistenceBackend {
    pub(super) fn installed(self) -> bool {
        match self {
            Self::Systemd => unit_path().is_file(),
            Self::Autostart => desktop_path().is_file(),
            Self::Unsupported => false,
        }
    }

    pub(super) fn ready(self) -> bool {
        match self {
            Self::Systemd => fs::read_to_string(unit_path()).is_ok_and(|text| {
                text == unit_contents(&super::current_exe()) && enabled().unwrap_or(false)
            }),
            Self::Autostart => fs::read_to_string(desktop_path())
                .is_ok_and(|text| text == desktop_contents(&super::current_exe())),
            Self::Unsupported => true,
        }
    }

    pub(super) fn status(self) -> DaemonServiceStatus {
        let installed = self.installed();
        DaemonServiceStatus {
            backend: self,
            installed,
            enabled: installed && (self == Self::Autostart || enabled().unwrap_or(false)),
            supervised: self == Self::Systemd && systemctl(&["is-active", "--quiet", UNIT]).is_ok(),
            linger: linger(),
        }
    }

    pub(super) fn install(self) -> io::Result<()> {
        match self {
            Self::Systemd => {
                let unit = unit_path();
                let installed = unit.try_exists()?;
                let changed = refresh(&unit, unit_contents)?;
                if installed && changed {
                    systemctl(&["daemon-reload"])?;
                }
                if !installed || !enabled()? {
                    systemctl(&["enable", UNIT])?;
                }
                // Older installations started the same daemon through a desktop entry.
                remove_desktop()?;
            }
            Self::Autostart => {
                refresh(&desktop_path(), desktop_contents)?;
            }
            Self::Unsupported => {}
        }
        Ok(())
    }
}

fn refresh(path: &Path, template: fn(&str) -> String) -> io::Result<bool> {
    let contents = template(&crate::executable::launch_path()?.to_string_lossy());
    if fs::read(path).is_ok_and(|bytes| bytes == contents.as_bytes()) {
        return Ok(false);
    }
    crate::integrations::hook_edit::atomic_write(path, contents.as_bytes())
        .map_err(io::Error::other)?;
    Ok(true)
}

fn remove_desktop() -> io::Result<()> {
    match fs::remove_file(desktop_path()) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub(super) fn uninstall() -> io::Result<()> {
    remove_desktop()?;
    let unit = unit_path();
    if unit.try_exists()? {
        systemctl(&["disable", UNIT])?;
        fs::remove_file(unit)?;
        systemctl(&["daemon-reload"])?;
    }
    Ok(())
}

pub(super) fn start() -> io::Result<bool> {
    if !unit_path().try_exists()? || !enabled()? {
        return Ok(false);
    }
    systemctl(&["start", UNIT])?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integrations::login_item;
    use crate::onboarding::testutil;
    use std::os::unix::fs::PermissionsExt;

    fn fake_tools() -> PathBuf {
        let home = testutil::throwaway_home();
        let systemctl = r#"#!/bin/sh
echo "$*" >> "$HOME/calls"
[ ! -f "$HOME/no-manager" ] || exit 1
case "$*" in
  '--user show --property=Version --value') echo 255 ;;
  '--user show askhuman-daemon.service --property=UnitFileState --value')
    if [ -f "$HOME/enabled" ]; then echo enabled; else echo disabled; fi ;;
  '--user is-active --quiet askhuman-daemon.service') [ -f "$HOME/active" ] ;;
  '--user enable askhuman-daemon.service') : > "$HOME/enabled" ;;
  '--user start askhuman-daemon.service')
    if [ -f "$HOME/fail" ]; then echo 'start failed' >&2; exit 1; fi
    : > "$HOME/active" ;;
  '--user disable askhuman-daemon.service')
    if [ -f "$HOME/fail" ]; then echo 'disable failed' >&2; exit 1; fi ;;
  '--user daemon-reload') ;;
  *) exit 2 ;;
esac
"#;
        let loginctl = r#"#!/bin/sh
echo "$*" >> "$HOME/calls"
[ "$1 $3 $4 $5" = 'show-user -p Linger --value' ] || exit 2
if [ -f "$HOME/linger" ]; then echo yes; else echo no; fi
"#;
        for (name, script) in [("systemctl", systemctl), ("loginctl", loginctl)] {
            let path = home.join(name);
            fs::write(&path, script).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        std::env::set_var("PATH", &home);
        home
    }

    #[test]
    fn user_unit_updates_do_not_interrupt_the_daemon_or_its_terminals() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "user_unit_updates_do_not_interrupt_the_daemon_or_its_terminals",
            );
        }
        let home = fake_tools();
        let service = backend();
        assert_eq!(service, PersistenceBackend::Systemd);
        assert!(!start().unwrap());
        PersistenceBackend::Autostart.install().unwrap();
        let gui = desktop_path().with_file_name("askhuman-guihost.desktop");
        fs::write(&gui, "independent").unwrap();
        service.install().unwrap();
        assert!(!desktop_path().exists());
        let unit = fs::read_to_string(unit_path()).unwrap();
        assert!(unit.contains(&format!(
            "ExecStart=\"{}\" daemon run",
            login_item::current_exe()
        )));
        assert!(unit.contains("Restart=on-failure\nKillMode=process"));
        assert!(unit.contains("WantedBy=default.target"));
        assert_eq!(
            service.status(),
            DaemonServiceStatus {
                backend: service,
                installed: true,
                enabled: true,
                supervised: false,
                linger: Some(false),
            }
        );
        assert!(service.ready());
        assert!(start().unwrap());
        assert!(service.status().supervised);

        service.install().unwrap();
        fs::write(unit_path(), "old template").unwrap();
        assert!(!service.ready());
        service.install().unwrap();
        assert_eq!(fs::read_to_string(unit_path()).unwrap(), unit);
        uninstall().unwrap();
        uninstall().unwrap();
        assert!(!unit_path().exists());
        assert_eq!(fs::read_to_string(gui).unwrap(), "independent");
        let calls = fs::read_to_string(home.join("calls")).unwrap();
        let changes: Vec<_> = calls
            .lines()
            .filter(|line| {
                !line.starts_with("--user show")
                    && !line.starts_with("--user is-active")
                    && !line.starts_with("show-user")
            })
            .collect();
        assert_eq!(
            changes,
            [
                "--user enable askhuman-daemon.service",
                "--user start askhuman-daemon.service",
                "--user daemon-reload",
                "--user disable askhuman-daemon.service",
                "--user daemon-reload",
            ]
        );
    }

    #[test]
    fn disabled_units_are_not_started_and_failures_reach_the_caller() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "disabled_units_are_not_started_and_failures_reach_the_caller",
            );
        }
        let home = fake_tools();
        let service = backend();
        service.install().unwrap();
        fs::remove_file(home.join("enabled")).unwrap();
        assert!(!service.ready());
        assert!(!start().unwrap());
        service.install().unwrap();
        assert!(service.ready());
        fs::write(home.join("fail"), "").unwrap();
        assert!(start().unwrap_err().to_string().contains("start failed"));
        assert!(uninstall()
            .unwrap_err()
            .to_string()
            .contains("disable failed"));
        assert!(unit_path().exists());
    }

    #[test]
    fn a_missing_manager_allows_desktop_or_running_only_and_reports_linger_independently() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "a_missing_manager_allows_desktop_or_running_only_and_reports_linger_independently",
            );
        }
        let home = fake_tools();
        fs::write(home.join("no-manager"), "").unwrap();
        fs::write(home.join("linger"), "").unwrap();
        assert_ne!(backend(), PersistenceBackend::Systemd);
        let headless = PersistenceBackend::Unsupported;
        headless.install().unwrap();
        assert!(headless.ready());
        assert_eq!(
            headless.status(),
            DaemonServiceStatus {
                backend: headless,
                installed: false,
                enabled: false,
                supervised: false,
                linger: Some(true),
            }
        );
        assert!(!desktop_path().exists());
        let graphical = PersistenceBackend::Autostart;
        graphical.install().unwrap();
        assert!(graphical.ready());
        assert!(graphical.status().enabled);
        assert!(!graphical.status().supervised);
        assert!(fs::read_to_string(desktop_path())
            .unwrap()
            .contains(" daemon start"));
        uninstall().unwrap();
        assert!(!desktop_path().exists());
    }

    #[test]
    fn isolated_instances_never_consult_or_modify_login_items() {
        if !testutil::in_child() {
            return testutil::run_in_child(
                module_path!(),
                "isolated_instances_never_consult_or_modify_login_items",
            );
        }
        let home = fake_tools();
        let files = [
            login_item::item_path(),
            login_item::daemon_item_path(),
            unit_path(),
        ];
        for path in &files {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "untouched").unwrap();
        }
        assert!(!login_item::instance_has_login_item());
        assert!(!login_item::needs_update());
        assert!(!login_item::daemon_is_installed());
        assert!(!login_item::daemon_needs_update());
        assert!(!login_item::daemon_persistence_ready());
        assert!(login_item::daemon_service_status().is_none());
        #[cfg(target_os = "linux")]
        assert!(!login_item::start_systemd_daemon().unwrap());
        login_item::ensure_installed().unwrap();
        login_item::uninstall().unwrap();
        login_item::sync_daemon(true).unwrap();
        login_item::sync_daemon(false).unwrap();
        for path in files {
            assert_eq!(fs::read_to_string(path).unwrap(), "untouched");
        }
        assert!(!home.join("calls").exists());
    }
}
