//! User-level launcher for the optional inbox. The terminal still gets normal CLI help.
use std::io;
use std::path::Path;

pub fn sync(enabled: bool) -> io::Result<()> {
    if crate::dev_instance::is_dev_instance_context()
        || crate::development::routing::keychain_withheld()
    {
        return Ok(());
    }
    install(
        &crate::paths::integration_home(),
        &std::env::current_exe()?,
        enabled,
    )
}

fn remove_file(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(target_os = "macos")]
fn install(home: &Path, exe: &Path, enabled: bool) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let bundle = home.join("Applications/AskHuman Inbox.app");
    let contents = bundle.join("Contents");
    let info = contents.join("Info.plist");
    let launcher = contents.join("MacOS/inbox");
    let icon = contents.join("Resources/AskHuman.icns");
    let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.askhuman.inbox-launcher</string>
<key>CFBundleName</key><string>AskHuman</string>
<key>CFBundleDisplayName</key><string>AskHuman</string>
<key>CFBundleExecutable</key><string>inbox</string>
<key>CFBundleIconFile</key><string>AskHuman.icns</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>1</string>
<key>LSUIElement</key><true/>
</dict></plist>"#;
    if bundle.exists() && std::fs::read_to_string(&info).as_deref().ok() != Some(plist) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            bundle.display().to_string(),
        ));
    }
    if !enabled {
        if !bundle.exists() {
            return Ok(());
        }
        for path in [&launcher, &icon, &info] {
            remove_file(path)?;
        }
        for dir in [
            contents.join("MacOS"),
            contents.join("Resources"),
            contents,
            bundle,
        ] {
            let _ = std::fs::remove_dir(dir);
        }
        return Ok(());
    }
    std::fs::create_dir_all(contents.join("MacOS"))?;
    std::fs::create_dir_all(contents.join("Resources"))?;
    std::fs::write(info, plist)?;
    std::fs::write(icon, include_bytes!("../../icons/icon.icns"))?;
    let path = exe.to_string_lossy().replace('\'', "'\\''");
    std::fs::write(&launcher, format!("#!/bin/sh\nexec '{path}' --inbox\n"))?;
    std::fs::set_permissions(launcher, std::fs::Permissions::from_mode(0o755))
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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn installs_and_removes_only_its_own_files() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Applications/AskHuman Inbox.app");
        let exe = Path::new("/Users/test user/AskHuman");
        install(dir.path(), exe, true).unwrap();
        let script = std::fs::read_to_string(app.join("Contents/MacOS/inbox")).unwrap();
        assert!(script.contains("exec '/Users/test user/AskHuman' --inbox"));
        install(dir.path(), exe, false).unwrap();
        assert!(!app.exists());
    }
}
