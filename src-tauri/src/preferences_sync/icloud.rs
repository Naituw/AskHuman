//! Resolve the iCloud Drive shortcut without creating anything during preview.
use super::*;
use std::{ffi::CString, os::macos::fs::MetadataExt};

unsafe extern "C" {
    fn ah_preferences_is_icloud(path: *const std::ffi::c_char) -> bool;
    fn ah_preferences_download(path: *const std::ffi::c_char) -> bool;
}

fn drive() -> PathBuf {
    crate::paths::integration_home().join("Library/Mobile Documents/com~apple~CloudDocs")
}

pub fn contains(folder: &Path) -> bool {
    folder.starts_with(drive())
}

pub fn default_folder() -> Result<PathBuf> {
    let dir = drive();
    let path = CString::new(dir.as_os_str().as_encoded_bytes())?;
    // The directory can survive signing out. Never create a local imitation of the drive.
    ensure!(
        dir.is_dir() && unsafe { ah_preferences_is_icloud(path.as_ptr()) },
        "icloud-unavailable"
    );
    Ok(dir.join("AskHuman"))
}

// macOS marks placeholders with SF_DATALESS (sys/stat.h), even for a fully downloaded parent.
fn download(path: &Path, kind: &str, progress: &impl Fn(&str)) -> Result<()> {
    const SF_DATALESS: u32 = 0x4000_0000;
    if fs::symlink_metadata(path).is_ok_and(|m| m.st_flags() & SF_DATALESS != 0) {
        let name = CString::new(path.as_os_str().as_encoded_bytes())?;
        progress(kind);
        // The Swift worker uses the path only for the duration of this call.
        ensure!(
            unsafe { ah_preferences_download(name.as_ptr()) },
            "icloud-download-pending"
        );
    }
    Ok(())
}

pub fn prepare(folder: &Path, progress: &impl Fn(&str)) -> Result<()> {
    let root = store::root(folder);
    download(folder, "folder", progress)?;
    if !root.try_exists()? {
        return Ok(());
    }
    ensure!(!root.is_symlink(), "invalid preferences directory");
    download(&root, "folder", progress)?;
    let profile = root.join("profile.json");
    ensure!(profile.try_exists()?, "icloud-download-pending");
    download(&profile, "profile", progress)?;
    let devices = root.join("devices");
    ensure!(!devices.is_symlink(), "invalid preferences directory");
    ensure!(devices.try_exists()?, "icloud-download-pending");
    download(&devices, "folder", progress)?;
    for entry in fs::read_dir(devices)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            download(&path, "device", progress)?;
        }
    }
    Ok(())
}
