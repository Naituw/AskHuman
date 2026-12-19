//! User-level launcher for the persistent inbox. The terminal still gets normal CLI help.
use std::io;
use std::path::Path;
#[cfg(target_os = "macos")]
use std::path::PathBuf;

fn config_lock() -> io::Result<crate::file_lock::FileLock> {
    crate::file_lock::FileLock::exclusive(&crate::paths::config_file().with_extension("lock"))
}

pub fn reconcile_from_config() -> io::Result<()> {
    let _lock = config_lock()?;
    sync(
        crate::config::AppConfig::load_without_secrets()
            .general
            .new_window_design,
    )
}

/// Callers hold config.lock through the launcher update.
pub fn sync(enabled: bool) -> io::Result<()> {
    #[cfg(test)]
    test_sync::record(enabled);
    if crate::development::routing::keychain_withheld() {
        return Ok(());
    }
    #[cfg(not(target_os = "macos"))]
    if crate::dev_instance::is_dev_instance_context() {
        return Ok(());
    }
    install(
        &crate::paths::integration_home(),
        &std::env::current_exe()?,
        enabled,
    )
}

#[cfg(target_os = "macos")]
pub fn bundle_id() -> &'static str {
    if crate::dev_instance::is_dev_instance_context() {
        "com.askhuman.inbox-launcher.dev"
    } else {
        "com.askhuman.inbox-launcher"
    }
}

#[cfg(target_os = "macos")]
fn bundle_name(dev: bool) -> &'static str {
    if dev {
        "AskHuman Dev Inbox.app"
    } else {
        "AskHuman Inbox.app"
    }
}

#[cfg(target_os = "macos")]
fn display_name(dev: bool) -> &'static str {
    if dev {
        "AskHuman Dev"
    } else {
        "AskHuman"
    }
}

#[cfg(target_os = "macos")]
pub fn ensure_helper_ready() -> io::Result<PathBuf> {
    if crate::development::routing::keychain_withheld() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "inbox helper unavailable in isolated test context",
        ));
    }
    let _lock = config_lock()?;
    if !crate::config::AppConfig::load_without_secrets()
        .general
        .new_window_design
    {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "inbox disabled in Classic mode",
        ));
    }
    let dev = crate::dev_instance::is_dev_instance_context();
    let home = crate::paths::integration_home();
    sync(true)?;
    Ok(home
        .join("Applications")
        .join(bundle_name(dev))
        .join("Contents/MacOS/inbox"))
}

fn remove_file(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(target_os = "macos")]
const HELPER_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/askhuman-inbox-helper"));

#[cfg(target_os = "macos")]
fn build_plist(id: &str, name: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{id}</string>
<key>CFBundleName</key><string>{name}</string>
<key>CFBundleDisplayName</key><string>{name}</string>
<key>CFBundleExecutable</key><string>inbox</string>
<key>CFBundleIconFile</key><string>AskHuman.icns</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>{ver}</string>
<key>CFBundleVersion</key><string>2</string>
<key>LSMinimumSystemVersion</key><string>11.0</string>
<key>LSUIElement</key><true/>
<key>NSPrincipalClass</key><string>NSApplication</string>
</dict></plist>"#,
        ver = env!("CARGO_PKG_VERSION"),
    )
}

#[cfg(target_os = "macos")]
fn is_owned_plist(existing: &str, id: &str) -> bool {
    existing.contains(&format!("<string>{id}</string>"))
}

#[cfg(target_os = "macos")]
fn sign_and_register_bundle(bundle: &Path, id: &str) {
    use std::process::{Command, Stdio};

    let _ = Command::new("/usr/bin/xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(bundle)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    let _ = Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", "-", "-i", id])
        .arg(bundle)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    let lsregister = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
    if Path::new(lsregister).is_file() {
        let _ = Command::new(lsregister)
            .arg("-f")
            .arg(bundle)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[cfg(target_os = "macos")]
fn install(home: &Path, exe: &Path, enabled: bool) -> io::Result<()> {
    install_macos(
        home,
        exe,
        enabled,
        crate::dev_instance::is_dev_instance_context(),
        !cfg!(test),
    )
}

#[cfg(target_os = "macos")]
fn install_macos(
    home: &Path,
    exe: &Path,
    enabled: bool,
    dev: bool,
    register_with_os: bool,
) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let id = if dev {
        "com.askhuman.inbox-launcher.dev"
    } else {
        "com.askhuman.inbox-launcher"
    };
    let name = display_name(dev);
    let bundle = home.join("Applications").join(bundle_name(dev));
    let contents = bundle.join("Contents");
    let info = contents.join("Info.plist");
    let launcher = contents.join("MacOS/inbox");
    let icon = contents.join("Resources/AskHuman.icns");
    let config_file = contents.join("Resources/launcher.json");
    let stamp_file = contents.join("Resources/helper.stamp");
    let code_sig_dir = contents.join("_CodeSignature");
    let code_resources = code_sig_dir.join("CodeResources");
    let plist = build_plist(id, name);

    if bundle.exists()
        && !std::fs::read_to_string(&info)
            .ok()
            .is_some_and(|existing| is_owned_plist(&existing, id))
    {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            bundle.display().to_string(),
        ));
    }

    if !enabled {
        if !bundle.exists() {
            return Ok(());
        }
        for path in [
            &launcher,
            &icon,
            &config_file,
            &stamp_file,
            &info,
            &code_resources,
        ] {
            remove_file(path)?;
        }
        for dir in [
            code_sig_dir,
            contents.join("MacOS"),
            contents.join("Resources"),
            contents,
            bundle,
        ] {
            let _ = std::fs::remove_dir(dir);
        }
        return Ok(());
    }

    let config_json = serde_json::json!({
        "exe": exe.to_string_lossy(),
    })
    .to_string();
    let icon_bytes = include_bytes!("../../icons/icon.icns");
    let expected_stamp = {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(plist.as_bytes());
        h.update(b"\0");
        h.update(config_json.as_bytes());
        h.update(b"\0");
        h.update(HELPER_BYTES);
        h.update(b"\0");
        h.update(icon_bytes);
        format!("{:x}", h.finalize())
    };

    let already_current = std::fs::read_to_string(&stamp_file).ok().as_deref()
        == Some(expected_stamp.as_str())
        && launcher.is_file()
        && (!register_with_os || code_resources.is_file());
    if already_current {
        return Ok(());
    }

    std::fs::create_dir_all(contents.join("MacOS"))?;
    std::fs::create_dir_all(contents.join("Resources"))?;
    std::fs::write(&info, &plist)?;
    std::fs::write(&icon, icon_bytes)?;
    std::fs::write(&config_file, &config_json)?;

    // Stage the executable beside its target and rename atomically so a running helper is never mutated in place.
    let staged = contents.join(format!("MacOS/.inbox.new.{}", std::process::id()));
    std::fs::write(&staged, HELPER_BYTES)?;
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
    if let Err(err) = std::fs::rename(&staged, &launcher) {
        let _ = std::fs::remove_file(&staged);
        return Err(err);
    }

    std::fs::write(&stamp_file, &expected_stamp)?;
    if register_with_os {
        sign_and_register_bundle(&bundle, id);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn install(home: &Path, exe: &Path, enabled: bool) -> io::Result<()> {
    let base = dirs::data_dir().unwrap_or_else(|| home.join(".local/share"));
    let dir = base.join("applications");
    let launcher = dir.join("askhuman-inbox.desktop");
    let icon = base.join("icons/askhuman-inbox.png");
    if !enabled {
        remove_file(&launcher)?;
        return remove_file(&icon);
    }
    std::fs::create_dir_all(dir)?;
    std::fs::create_dir_all(base.join("icons"))?;
    std::fs::write(&icon, include_bytes!("../../icons/128x128.png"))?;
    let path = exe
        .to_string_lossy()
        .replace('%', "%%")
        .replace('"', "\\\"");
    std::fs::write(launcher, format!("[Desktop Entry]\nType=Application\nName=AskHuman\nExec=\"{path}\" --inbox\nIcon={}\nTerminal=false\nCategories=Utility;\n", icon.display()))
}

#[cfg(target_os = "windows")]
fn install(_: &Path, exe: &Path, enabled: bool) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    let app_data = dirs::data_dir().ok_or_else(|| io::Error::other("AppData unavailable"))?;
    let programs = app_data.join("Microsoft/Windows/Start Menu/Programs");
    let path = programs.join("AskHuman Inbox.lnk");
    if !enabled {
        return remove_file(&path);
    }
    std::fs::create_dir_all(programs)?;
    let status = std::process::Command::new("powershell.exe")
        .creation_flags(0x08000000)
        .args(["-NoProfile", "-NonInteractive", "-Command",
            "$s=(New-Object -ComObject WScript.Shell).CreateShortcut($env:AH_SHORTCUT); $s.TargetPath=$env:AH_EXE; $s.Arguments='--inbox'; $s.WindowStyle=7; $s.Save()"])
        .env("AH_SHORTCUT", path)
        .env("AH_EXE", exe)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("Cannot create AskHuman shortcut"))
    }
}

#[cfg(test)]
pub(crate) mod test_sync {
    use std::sync::Mutex;

    static CALLS: Mutex<Vec<bool>> = Mutex::new(Vec::new());

    pub(crate) fn record(enabled: bool) {
        CALLS.lock().unwrap().push(enabled);
    }

    pub(crate) fn take() -> Vec<bool> {
        std::mem::take(&mut *CALLS.lock().unwrap())
    }
}

#[cfg(test)]
mod isolated_tests {
    use super::*;

    /// Isolated instances must not create or remove the real Start Menu / Applications launcher.
    #[test]
    fn isolated_sync_leaves_the_real_launcher_untouched() {
        const CHILD: &str = "ASKHUMAN_TEST_INBOX_LAUNCHER_ISOLATED_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let root = tempfile::tempdir().unwrap();
            let home = root.path().canonicalize().unwrap();
            let state = home.join("state");
            std::fs::create_dir(&state).unwrap();
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "integrations::inbox_launcher::isolated_tests::isolated_sync_leaves_the_real_launcher_untouched",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env("HOME", &home)
                .env(
                    crate::development::routing::TARGET_ENV,
                    crate::development::testkit::isolated_target_json(&state),
                )
                .output()
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "stdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        assert!(crate::development::routing::keychain_withheld());
        let before = launcher_fingerprint();
        sync(true).unwrap();
        sync(false).unwrap();
        let mut cfg = crate::config::AppConfig::default();
        cfg.general.new_window_design = false;
        cfg.save_to(&crate::paths::config_file()).unwrap();
        reconcile_from_config().unwrap();
        cfg.general.new_window_design = true;
        cfg.save_to(&crate::paths::config_file()).unwrap();
        reconcile_from_config().unwrap();
        assert_eq!(test_sync::take(), vec![true, false, false, true]);
        assert_eq!(launcher_fingerprint(), before);
    }

    fn launcher_fingerprint() -> Option<(bool, Option<std::time::SystemTime>)> {
        let path = real_launcher_path()?;
        let meta = std::fs::metadata(&path).ok();
        Some((path.exists(), meta.and_then(|m| m.modified().ok())))
    }

    fn real_launcher_path() -> Option<std::path::PathBuf> {
        #[cfg(target_os = "windows")]
        {
            let app_data = dirs::data_dir()?;
            Some(app_data.join("Microsoft/Windows/Start Menu/Programs/AskHuman Inbox.lnk"))
        }
        #[cfg(target_os = "macos")]
        {
            Some(
                crate::paths::account::home()
                    .ok()?
                    .join("Applications/AskHuman Inbox.app"),
            )
        }
        #[cfg(target_os = "linux")]
        {
            let base = dirs::data_dir()?;
            Some(base.join("applications/askhuman-inbox.desktop"))
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        {
            None
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn installs_upgrades_and_removes_only_its_own_files() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Applications/AskHuman Inbox.app");
        let exe = Path::new("/Users/test user/AskHuman");

        // Simulate a legacy shell-script bundle from an older version.
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            "<plist><dict><key>CFBundleIdentifier</key><string>com.askhuman.inbox-launcher</string></dict></plist>",
        )
        .unwrap();
        std::fs::write(app.join("Contents/MacOS/inbox"), "#!/bin/sh\nexec old\n").unwrap();

        // Upgrade replaces the shell script with the native helper and writes launcher.json.
        install_macos(dir.path(), exe, true, false, false).unwrap();
        let cfg: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(app.join("Contents/Resources/launcher.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(cfg["exe"], "/Users/test user/AskHuman");
        assert_eq!(
            std::fs::read(app.join("Contents/MacOS/inbox")).unwrap(),
            HELPER_BYTES
        );
        assert!(HELPER_BYTES.len() > 1024);

        // Clean removal removes the bundle completely.
        install_macos(dir.path(), exe, false, false, false).unwrap();
        assert!(!app.exists());
    }

    #[test]
    fn refuses_unrelated_bundle_with_different_identifier() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Applications/AskHuman Inbox.app");
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            "<plist><dict><key>CFBundleIdentifier</key><string>com.example.other</string></dict></plist>",
        )
        .unwrap();
        let err =
            install_macos(dir.path(), Path::new("/bin/true"), true, false, false).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn dev_instance_uses_isolated_dev_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let exe = Path::new("/tmp/dev/AskHuman");
        install_macos(dir.path(), exe, true, true, false).unwrap();
        let dev_app = dir.path().join("Applications/AskHuman Dev Inbox.app");
        let plist = std::fs::read_to_string(dev_app.join("Contents/Info.plist")).unwrap();
        assert!(plist.contains("com.askhuman.inbox-launcher.dev"));
        assert!(plist.contains("AskHuman Dev"));
        install_macos(dir.path(), exe, false, true, false).unwrap();
        assert!(!dev_app.exists());
    }
}
