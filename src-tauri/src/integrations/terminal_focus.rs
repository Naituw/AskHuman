//! Focus the exact terminal surface registered for an Agent session.
//!
//! macOS sessions keep the existing TTY-based Terminal.app/iTerm2 adapters. Linux Rex focus
//! selects any connected local `kind == "app"` client and currently falls back to `rex-rune`
//! (a third-party/unofficial client) when launching a window; official Rex Linux client detection
//! will be added or replace this fallback once available. AskHuman-created
//! Windows sessions use either a UUID-named Windows Terminal window with a suppressed application
//! title, or a dedicated system console window (`CREATE_NEW_CONSOLE`) when `wt.exe` is absent. The
//! launch helper captures that exact top-level HWND while the window is active. Focus validates the
//! persisted HWND, process identity, and terminal owner before activating it (and for Windows
//! Terminal, asking the known-live named window to select tab 0 so `wt.exe` cannot create a
//! replacement window for a stale identity).

// Only the Windows build calls this; it stays target-independent so its tests run everywhere.
#[cfg_attr(target_os = "macos", allow(dead_code))]
const WINDOWS_TERMINAL_KIND: &str = "windows-terminal";

// Only the Windows build calls this; it stays target-independent so its tests run everywhere.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn windows_terminal_kind() -> &'static str {
    WINDOWS_TERMINAL_KIND
}

// Only the Windows build calls this; it stays target-independent so its tests run everywhere.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn windows_terminal_identity(launch_id: &str) -> Result<(String, String), String> {
    let id = uuid::Uuid::parse_str(launch_id)
        .map_err(|_| "focus terminal: invalid registered launch identity".to_string())?
        .hyphenated()
        .to_string();
    Ok((format!("askhuman-{id}"), format!("AskHuman Agent [{id}]")))
}

/// Both the tray and Console prepare a hidden child before Rex inspects its current placement.
pub async fn focus_agent_terminal(
    pid: Option<u32>,
    launch_id: Option<String>,
) -> Result<(), String> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let terminal =
            tokio::task::spawn_blocking(move || pid.and_then(crate::agents::detect::terminal_kind))
                .await
                .map_err(|e| e.to_string())?;
        let prepared = if terminal == Some("rex") || (pid.is_none() && launch_id.is_some()) {
            let edit = crate::agents::session_edit::Op::PrepareRexFocus { pid, launch_id };
            let receipt = tokio::time::timeout(
                std::time::Duration::from_secs(8),
                crate::client::session_edit(edit),
            )
            .await
            .ok()
            .and_then(Result::ok);
            if let Some(failure) = receipt.as_ref().filter(|v| v["ok"] == false) {
                if let Some(error) = failure["error"]
                    .as_str()
                    .or_else(|| failure["reason"].as_str())
                {
                    return Err(format!("focus terminal: {error}"));
                }
            }
            receipt
        } else {
            None
        };
        tokio::task::spawn_blocking(move || match (pid, terminal) {
            #[cfg(target_os = "macos")]
            (Some(pid), Some("apple-terminal")) => {
                run_focus_script(&apple_terminal_script(&tty_device(pid)?))
            }
            #[cfg(target_os = "macos")]
            (Some(pid), Some("iterm2")) => run_focus_script(&iterm2_script(&tty_device(pid)?)),
            (None, _) | (_, Some("rex")) => focus_rex_terminal(pid, prepared.as_ref()),
            (_, other) => Err(format!(
                "focus terminal: unsupported terminal {}",
                other.unwrap_or("unknown")
            )),
        })
        .await
        .map_err(|e| e.to_string())?
    }
    #[cfg(target_os = "windows")]
    {
        let _ = pid;
        let launch_id = launch_id
            .ok_or_else(|| "focus terminal: no registered Windows Terminal identity".to_string())?;
        tokio::task::spawn_blocking(move || focus_windows_terminal(&launch_id))
            .await
            .map_err(|e| e.to_string())?
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (pid, launch_id);
        Err("focus terminal: unsupported on this platform".to_string())
    }
}

// Only the Windows build calls this; it stays target-independent so its tests run everywhere.
#[cfg_attr(target_os = "macos", allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct WindowCandidate {
    handle: isize,
    title: String,
    class_name: String,
    executable: Option<String>,
    process_id: u32,
}

// Only the Windows build calls this; it stays target-independent so its tests run everywhere.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn is_windows_terminal(candidate: &WindowCandidate) -> bool {
    candidate
        .executable
        .as_deref()
        .and_then(|path| path.rsplit(['/', '\\']).next())
        .is_some_and(|name| name.eq_ignore_ascii_case("WindowsTerminal.exe"))
}

// Only the Windows build calls this; it stays target-independent so its tests run everywhere.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn is_windows_console_host(candidate: &WindowCandidate) -> bool {
    candidate
        .class_name
        .eq_ignore_ascii_case("ConsoleWindowClass")
        || is_windows_terminal(candidate)
}

// Only the Windows build calls this; it stays target-independent so its tests run everywhere.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn select_registered_windows_terminal(
    candidates: &[WindowCandidate],
    expected_title: &str,
) -> Result<isize, String> {
    let matches: Vec<_> = candidates
        .iter()
        .filter(|candidate| candidate.title == expected_title)
        .filter(|candidate| is_windows_terminal(candidate))
        .collect();
    match matches.as_slice() {
        [candidate] => Ok(candidate.handle),
        [] => Err("focus terminal: registered Windows Terminal window was not found".to_string()),
        _ => Err("focus terminal: registered Windows Terminal identity is ambiguous".to_string()),
    }
}

// Only the Windows build calls this; it stays target-independent so its tests run everywhere.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn select_registered_console_host(
    candidates: &[WindowCandidate],
    expected_title: &str,
) -> Result<isize, String> {
    let matches: Vec<_> = candidates
        .iter()
        .filter(|candidate| candidate.title == expected_title)
        .filter(|candidate| is_windows_console_host(candidate))
        .collect();
    match matches.as_slice() {
        [candidate] => Ok(candidate.handle),
        [] => Err("focus terminal: registered console window was not found".to_string()),
        _ => Err("focus terminal: registered console identity is ambiguous".to_string()),
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum WindowsTerminalHost {
    #[default]
    WindowsTerminal,
    ConsoleHost,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct WindowsTerminalRegistration {
    launch_id: String,
    handle: u64,
    process_id: u32,
    #[serde(default)]
    host: WindowsTerminalHost,
}

#[cfg(target_os = "windows")]
fn registration_path(launch_id: &str) -> std::path::PathBuf {
    crate::paths::state_dir()
        .join("windows-terminal")
        .join(format!("{launch_id}.json"))
}

/// Capture the dedicated Windows Terminal or system console HWND while the launch window's fixed
/// title is active. The helper runs inside that window before starting the Agent, so this is the
/// reliable point to bind the launch UUID to a cross-process Win32 identity.
#[cfg(target_os = "windows")]
pub fn register_windows_terminal_window(launch_id: &str, console_host: bool) -> Result<(), String> {
    let id = uuid::Uuid::parse_str(launch_id)
        .map_err(|_| "focus terminal: invalid registered launch identity".to_string())?
        .hyphenated()
        .to_string();
    let (_, expected_title) = windows_terminal_identity(&id)?;
    let (candidate, host) = if console_host {
        (
            capture_console_host_window(&expected_title)?,
            WindowsTerminalHost::ConsoleHost,
        )
    } else {
        (
            capture_named_windows_terminal(&expected_title)?,
            WindowsTerminalHost::WindowsTerminal,
        )
    };

    let registration = WindowsTerminalRegistration {
        launch_id: id.clone(),
        handle: candidate.handle as u64,
        process_id: candidate.process_id,
        host,
    };
    let path = registration_path(&id);
    let parent = path
        .parent()
        .ok_or_else(|| "focus terminal: invalid registration path".to_string())?;
    std::fs::create_dir_all(parent).map_err(|error| {
        format!("focus terminal: cannot create registration directory: {error}")
    })?;
    let temp = parent.join(format!(".{id}.tmp"));
    let bytes = serde_json::to_vec(&registration)
        .map_err(|error| format!("focus terminal: cannot encode registration: {error}"))?;
    std::fs::write(&temp, bytes)
        .map_err(|error| format!("focus terminal: cannot write registration: {error}"))?;
    std::fs::rename(&temp, &path)
        .map_err(|error| format!("focus terminal: cannot commit registration: {error}"))?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn capture_named_windows_terminal(expected_title: &str) -> Result<WindowCandidate, String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let candidates = enumerate_windows(expected_title)?;
        match select_registered_windows_terminal(&candidates, expected_title) {
            Ok(handle) => {
                return candidates
                    .into_iter()
                    .find(|candidate| candidate.handle == handle)
                    .ok_or_else(|| "focus terminal: registered window disappeared".to_string());
            }
            Err(error) if error.ends_with("was not found") => {}
            Err(error) => return Err(error),
        }
        if std::time::Instant::now() >= deadline {
            return Err("focus terminal: launched Windows Terminal window was not found".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[cfg(target_os = "windows")]
fn capture_console_host_window(expected_title: &str) -> Result<WindowCandidate, String> {
    use windows_sys::Win32::System::Console::{GetConsoleWindow, SetConsoleTitleW};
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;

    let mut title_wide: Vec<u16> = expected_title.encode_utf16().collect();
    title_wide.push(0);
    unsafe {
        let _ = SetConsoleTitleW(title_wide.as_ptr());
    }

    let console_hwnd = unsafe { GetConsoleWindow() };
    if !console_hwnd.is_null() && unsafe { IsWindowVisible(console_hwnd) } != 0 {
        if let Some(candidate) = window_candidate(console_hwnd) {
            if candidate
                .class_name
                .eq_ignore_ascii_case("ConsoleWindowClass")
            {
                return Ok(candidate);
            }
        }
    }

    // When the OS default terminal delegates `CREATE_NEW_CONSOLE` to Windows Terminal,
    // `GetConsoleWindow()` returns a hidden `PseudoConsoleWindow`; capture the visible host window
    // by its exact title instead.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let candidates = enumerate_windows(expected_title)?;
        match select_registered_console_host(&candidates, expected_title) {
            Ok(handle) => {
                return candidates
                    .into_iter()
                    .find(|candidate| candidate.handle == handle)
                    .ok_or_else(|| "focus terminal: registered window disappeared".to_string());
            }
            Err(error) if error.ends_with("was not found") => {}
            Err(error) => return Err(error),
        }
        if std::time::Instant::now() >= deadline {
            return Err("focus terminal: launched console window was not found".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[cfg(target_os = "windows")]
fn focus_windows_terminal(launch_id: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::Threading::{
        AttachThreadInput, GetCurrentThreadId, CREATE_NO_WINDOW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindow,
        SetForegroundWindow, ShowWindowAsync, SW_RESTORE,
    };

    let (window_name, expected_title) = windows_terminal_identity(launch_id)?;
    let path = registration_path(launch_id);
    let registration: WindowsTerminalRegistration = std::fs::read(&path)
        .map_err(|_| "focus terminal: registered Windows Terminal window was not found".to_string())
        .and_then(|bytes| {
            serde_json::from_slice(&bytes)
                .map_err(|_| "focus terminal: invalid Windows Terminal registration".to_string())
        })?;
    if registration.launch_id != launch_id {
        return Err("focus terminal: Windows Terminal registration mismatch".into());
    }
    let hwnd = registration.handle as HWND;
    if unsafe { IsWindow(hwnd) } == 0 {
        let _ = std::fs::remove_file(&path);
        return Err("focus terminal: registered Windows Terminal window was not found".into());
    }
    let candidate = window_candidate(hwnd).ok_or_else(|| {
        let _ = std::fs::remove_file(&path);
        "focus terminal: registered Windows Terminal window was not found".to_string()
    })?;
    let host_matches = match registration.host {
        WindowsTerminalHost::WindowsTerminal => is_windows_terminal(&candidate),
        WindowsTerminalHost::ConsoleHost => is_windows_console_host(&candidate),
    };
    if candidate.process_id != registration.process_id || !host_matches {
        let _ = std::fs::remove_file(&path);
        return Err("focus terminal: stale Windows Terminal registration".into());
    }

    if registration.host == WindowsTerminalHost::WindowsTerminal {
        // The stored HWND proves the dedicated named window still exists, so routing this fixed
        // `focus-tab` command cannot create the phantom window that an unvalidated `wt -w` can.
        let terminal = super::agent_launch::resolve_windows_terminal()
            .ok_or_else(|| "focus terminal: wt.exe is unavailable".to_string())?;
        let status = std::process::Command::new(terminal)
            .args(["-w", &window_name, "focus-tab", "-t", "0"])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|error| format!("focus terminal: wt.exe failed: {error}"))?;
        if !status.success() {
            return Err("focus terminal: Windows Terminal rejected focus-tab".into());
        }

        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
        while window_title(hwnd).as_deref() != Some(expected_title.as_str()) {
            if std::time::Instant::now() >= deadline {
                return Err("focus terminal: registered tab did not become active".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }

    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindowAsync(hwnd, SW_RESTORE);
        }
        BringWindowToTop(hwnd);
        if SetForegroundWindow(hwnd) != 0 {
            return Ok(());
        }

        // Windows can reject a background Tauri worker despite a real user click. Temporarily
        // join the foreground and target input queues, retry activation, then always detach.
        let current_thread = GetCurrentThreadId();
        let foreground = GetForegroundWindow();
        let foreground_thread = if foreground.is_null() {
            0
        } else {
            GetWindowThreadProcessId(foreground, std::ptr::null_mut())
        };
        let target_thread = GetWindowThreadProcessId(hwnd, std::ptr::null_mut());
        let attached_foreground = foreground_thread != 0
            && foreground_thread != current_thread
            && AttachThreadInput(current_thread, foreground_thread, 1) != 0;
        let attached_target = target_thread != 0
            && target_thread != current_thread
            && target_thread != foreground_thread
            && AttachThreadInput(current_thread, target_thread, 1) != 0;
        BringWindowToTop(hwnd);
        let focused = SetForegroundWindow(hwnd) != 0;
        if attached_target {
            AttachThreadInput(current_thread, target_thread, 0);
        }
        if attached_foreground {
            AttachThreadInput(current_thread, foreground_thread, 0);
        }
        if !focused {
            return Err("focus terminal: Windows refused to activate the registered window".into());
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
struct WindowEnumeration<'a> {
    expected_title: &'a str,
    candidates: Vec<WindowCandidate>,
}

#[cfg(target_os = "windows")]
unsafe extern "system" fn enum_window(
    hwnd: windows_sys::Win32::Foundation::HWND,
    lparam: windows_sys::Win32::Foundation::LPARAM,
) -> windows_sys::core::BOOL {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    };

    let enumeration = &mut *(lparam as *mut WindowEnumeration<'_>);
    if IsWindowVisible(hwnd) == 0 {
        return 1;
    }
    let mut title = [0u16; 256];
    let title_len = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32);
    if title_len <= 0 {
        return 1;
    }
    let title = String::from_utf16_lossy(&title[..title_len as usize]);
    if title != enumeration.expected_title {
        return 1;
    }
    let mut class_name = [0u16; 128];
    let class_len = GetClassNameW(hwnd, class_name.as_mut_ptr(), class_name.len() as i32);
    let class_name = if class_len > 0 {
        String::from_utf16_lossy(&class_name[..class_len as usize])
    } else {
        String::new()
    };
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, &mut pid);
    let executable = crate::agents::detect::inspect_process(pid).and_then(|value| value.executable);
    enumeration.candidates.push(WindowCandidate {
        handle: hwnd as isize,
        title,
        class_name,
        executable,
        process_id: pid,
    });
    1
}

#[cfg(target_os = "windows")]
fn window_title(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowTextW;

    let mut title = [0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) };
    (len > 0).then(|| String::from_utf16_lossy(&title[..len as usize]))
}

#[cfg(target_os = "windows")]
fn window_candidate(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<WindowCandidate> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowThreadProcessId};

    let title = window_title(hwnd).unwrap_or_default();
    let mut class_name = [0u16; 128];
    let class_len =
        unsafe { GetClassNameW(hwnd, class_name.as_mut_ptr(), class_name.len() as i32) };
    let class_name = if class_len > 0 {
        String::from_utf16_lossy(&class_name[..class_len as usize])
    } else {
        String::new()
    };
    let mut process_id = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut process_id) };
    if process_id == 0 {
        return None;
    }
    let executable =
        crate::agents::detect::inspect_process(process_id).and_then(|value| value.executable);
    Some(WindowCandidate {
        handle: hwnd as isize,
        title,
        class_name,
        executable,
        process_id,
    })
}

#[cfg(target_os = "windows")]
fn enumerate_windows(expected_title: &str) -> Result<Vec<WindowCandidate>, String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::EnumWindows;

    let mut enumeration = WindowEnumeration {
        expected_title,
        candidates: Vec::new(),
    };
    let ok = unsafe {
        EnumWindows(
            Some(enum_window),
            (&mut enumeration as *mut WindowEnumeration<'_>) as isize,
        )
    };
    if ok == 0 {
        return Err(format!(
            "focus terminal: failed to enumerate windows: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(enumeration.candidates)
}

/// Return the controlling terminal device, such as `/dev/ttys003`.
#[cfg(target_os = "macos")]
fn tty_device(pid: u32) -> Result<String, String> {
    let out = std::process::Command::new("ps")
        .args(["-o", "tty=", "-p", &pid.to_string()])
        .output()
        .map_err(|e| format!("ps failed: {e}"))?;
    if !out.status.success() {
        return Err(format!("process {pid} not found"));
    }
    let tty = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if tty.is_empty() || tty.contains('?') || tty == "-" {
        return Err(format!("process {pid} has no controlling terminal"));
    }
    Ok(if tty.starts_with("/dev/") {
        tty
    } else {
        format!("/dev/{tty}")
    })
}

#[cfg(target_os = "macos")]
fn apple_terminal_script(dev: &str) -> String {
    // Terminal's `windows` collection can include non-TTWindow auxiliary panels whose AppleScript
    // class is `item` and which throw -1728 when asked for `tabs`. Filter to `window` instances
    // and break out as soon as the matching tab is focused.
    format!(
        r#"tell application "Terminal"
    set theTTY to "{dev}"
    set didFocus to false
    repeat with w in windows
        if class of w is window then
            repeat with tb in tabs of w
                if (tty of tb) is theTTY then
                    set selected of tb to true
                    if miniaturized of w then set miniaturized of w to false
                    set frontmost of w to true
                    set didFocus to true
                    exit repeat
                end if
            end repeat
            if didFocus then exit repeat
        end if
    end repeat
    if didFocus then activate
    return didFocus
end tell"#
    )
}

#[cfg(target_os = "macos")]
fn iterm2_script(dev: &str) -> String {
    format!(
        r#"tell application id "com.googlecode.iterm2"
    set theTTY to "{dev}"
    set didFocus to false
    repeat with w in windows
        repeat with t in tabs of w
            repeat with s in sessions of t
                if (tty of s) is theTTY then
                    tell w to select
                    tell t to select
                    tell s to select
                    set didFocus to true
                    exit repeat
                end if
            end repeat
            if didFocus then exit repeat
        end repeat
        if didFocus then exit repeat
    end repeat
    if didFocus then activate
    return didFocus
end tell"#
    )
}

#[cfg(target_os = "macos")]
fn run_focus_script(script: &str) -> Result<(), String> {
    let out = std::process::Command::new("osascript")
        .arg("-e")
        .arg(script)
        .output()
        .map_err(|e| format!("osascript failed: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    if String::from_utf8_lossy(&out.stdout).trim() == "true" {
        Ok(())
    } else {
        Err("no matching terminal tab/session found".to_string())
    }
}

#[cfg(target_os = "macos")]
const REX_BUNDLE_ID: &str = "com.superlogical.rex";
#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
pub(crate) const REX_REMOTE_CONTROL_REQUIRED: &str = "rex_remote_control_required";

#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
fn is_rex_remote_control_disabled_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("remote control") || lower.contains("not accepting actions")
}

#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
fn rex_session_window_count(raw: &[u8]) -> Option<usize> {
    let value: serde_json::Value = serde_json::from_slice(raw).ok()?;
    value.get("windows")?.as_array().map(Vec::len)
}

#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RexBlockLocation {
    pub(crate) session_id: String,
    pub(crate) window_id: Option<String>,
    pub(crate) owner: Option<String>,
}

#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
pub(crate) fn parse_rex_block_inspect(raw: &[u8]) -> Result<RexBlockLocation, String> {
    let value: serde_json::Value = serde_json::from_slice(raw)
        .map_err(|e| format!("focus terminal: invalid rex block inspect JSON: {e}"))?;
    let session_id = value
        .get("session_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "focus terminal: rex block inspect returned no session_id".to_string())?
        .to_string();
    let block = value.get("block");
    let window_id = block
        .and_then(|b| b.get("window_id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    let owner = block
        .and_then(|b| b.get("owner"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    Ok(RexBlockLocation {
        session_id,
        window_id,
        owner,
    })
}

#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct LocalRexClient {
    client_id: String,
    pid: Option<u32>,
}

/// Select a connected local GUI Rex client for `platform` (`"macos"` or `"linux"`).
/// On Linux this matches any local `kind == "app"` client generically so official Rex Linux
/// client detection can be added or replace the unofficial `rex-rune` fallback once available.
#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
fn select_rex_local_client(
    raw: &[u8],
    platform: &str,
    session_id: &str,
    owner: Option<&str>,
) -> Option<LocalRexClient> {
    let value: serde_json::Value = serde_json::from_slice(raw).ok()?;
    let clients = value.get("clients")?.as_array()?;
    let mut local_apps: Vec<(&str, bool, Option<u32>)> = Vec::new();
    for client in clients {
        if client.get("connection_state").and_then(|v| v.as_str()) != Some("connected") {
            continue;
        }
        let Some(info) = client.get("info") else {
            continue;
        };
        if info.get("kind").and_then(|v| v.as_str()) != Some("app")
            || info.get("platform").and_then(|v| v.as_str()) != Some(platform)
        {
            continue;
        }
        let Some(principal) = client.get("principal") else {
            continue;
        };
        if principal.get("transport").and_then(|v| v.as_str()) != Some("unix") {
            continue;
        }
        let Some(client_id) = client
            .get("client_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            continue;
        };
        let pid = principal
            .get("pid")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok());
        let has_session = client
            .get("session_ids")
            .and_then(|v| v.as_array())
            .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(session_id)));
        local_apps.push((client_id, has_session, pid));
    }
    let chosen = owner
        .and_then(|owner_id| local_apps.iter().find(|(id, _, _)| *id == owner_id))
        .or_else(|| local_apps.iter().find(|(_, has_session, _)| *has_session))
        .or_else(|| local_apps.first())?;
    Some(LocalRexClient {
        client_id: chosen.0.to_string(),
        pid: chosen.2,
    })
}

#[cfg(test)]
fn select_rex_macos_client(raw: &[u8], session_id: &str, owner: Option<&str>) -> Option<String> {
    select_rex_local_client(raw, "macos", session_id, owner).map(|client| client.client_id)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn current_rex_platform() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "macos"
    }
    #[cfg(target_os = "linux")]
    {
        "linux"
    }
}

/// Resolves the trusted Rex CLI binary. Never honors `REX_BIN_DIR` from an inspected target
/// process environment so a child process cannot redirect execution to an arbitrary binary.
#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
pub(crate) fn resolve_rex_binary(home_dir: Option<&std::path::Path>) -> std::path::PathBuf {
    if let Some(home) = home_dir {
        let candidate = home.join(
            "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex",
        );
        if candidate.is_file() {
            return candidate;
        }
    }
    std::path::PathBuf::from("rex")
}

#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
pub(crate) fn validate_rex_arg<'a>(raw: &'a str, label: &str) -> Result<&'a str, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err(format!("focus terminal: invalid {label}"));
    }
    Ok(trimmed)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn rex_command(
    rex_bin: &std::path::Path,
    server: Option<&str>,
) -> std::process::Command {
    let mut cmd = std::process::Command::new(rex_bin);
    cmd.arg("--autostart=false");
    if let Some(server) = server.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.args(["-S", server]);
    }
    cmd
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn run_rex_command(mut cmd: std::process::Command, action: &str) -> Result<Vec<u8>, String> {
    let out = cmd
        .output()
        .map_err(|e| format!("focus terminal: rex {action} failed to launch: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("focus terminal: rex {action} failed: {stderr}"));
    }
    Ok(out.stdout)
}

#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
fn rex_only_session_matches(raw: &[u8], session_id: &str) -> bool {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(raw) else {
        return false;
    };
    let Some(sessions) = value.get("sessions").and_then(|v| v.as_array()) else {
        return false;
    };
    sessions.len() == 1
        && sessions[0].get("session_id").and_then(|v| v.as_str()) == Some(session_id)
}

#[cfg(target_os = "macos")]
fn rex_show_session_script(session_id: &str) -> String {
    let bare_id = session_id.strip_prefix("session:").unwrap_or(session_id);
    let escaped_full = session_id.replace('\\', "\\\\").replace('"', "\\\"");
    let escaped_bare = bare_id.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        r#"tell application id "{REX_BUNDLE_ID}"
    set targetId to "{escaped_full}"
    set bareId to "{escaped_bare}"
    set didShow to false
    repeat with s in sessions
        if (remote of s is false) and ((id of s) is targetId or (id of s) is bareId or (id of s) ends with targetId or (id of s) ends with bareId) then
            show s
            set didShow to true
            exit repeat
        end if
    end repeat
    return didShow
end tell"#
    )
}

#[cfg(target_os = "macos")]
fn activate_rex_app() -> Result<(), String> {
    let status = std::process::Command::new("open")
        .args(["-b", REX_BUNDLE_ID])
        .status()
        .map_err(|e| format!("focus terminal: failed to activate Rex: {e}"))?;
    if !status.success() {
        return Err("focus terminal: open failed to activate Rex".to_string());
    }
    Ok(())
}

#[cfg(any(target_os = "linux", test))]
fn rex_rune_launch_args(
    server: Option<&str>,
    session_id: &str,
    block_id: Option<&str>,
) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(server) = server.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--endpoint".to_string());
        args.push(server.to_string());
    }
    args.push("--session".to_string());
    args.push(session_id.to_string());
    if let Some(block_id) = block_id.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--block".to_string());
        args.push(block_id.to_string());
    }
    args
}

#[cfg(any(target_os = "linux", test))]
fn resolve_hyprland_signature_in(
    env_sig: Option<&str>,
    runtime_dir: Option<&std::path::Path>,
) -> Option<String> {
    if let Some(sig) = env_sig.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(sig.to_string());
    }
    let hypr_dir = runtime_dir?.join("hypr");
    let entries = std::fs::read_dir(hypr_dir).ok()?;
    let mut candidates: Vec<(Option<std::time::SystemTime>, String)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let socket = path.join(".socket.sock");
        let Ok(meta) = std::fs::metadata(&socket) else {
            continue;
        };
        #[cfg(unix)]
        let is_socket = std::os::unix::fs::FileTypeExt::is_socket(&meta.file_type());
        #[cfg(not(unix))]
        let is_socket = meta.is_file();
        if !is_socket {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        candidates.push((meta.modified().ok(), name));
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    candidates.into_iter().next().map(|(_, name)| name)
}

#[cfg(target_os = "linux")]
fn find_executable_in_path(name: &str) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| {
            std::fs::metadata(candidate)
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
}

/// Best-effort window activation for the selected local Linux Rex GUI client PID.
/// Note: `rex-rune` is currently used as a temporary unofficial client; official Rex Linux
/// client detection/activation will be added or replace it once available.
#[cfg(target_os = "linux")]
fn activate_linux_rex_window(client_pid: Option<u32>) -> Result<(), String> {
    let pid = client_pid
        .ok_or_else(|| "focus terminal: Linux Rex client pid is unavailable".to_string())?;
    let pid_str = pid.to_string();

    if let Some(hyprctl) = find_executable_in_path("hyprctl") {
        let env_sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok();
        let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
        if let Some(sig) =
            resolve_hyprland_signature_in(env_sig.as_deref(), runtime_dir.as_deref())
        {
            let mut cmd = std::process::Command::new(hyprctl);
            crate::development::routing::scrub_external_command_env(&mut cmd);
            cmd.env("HYPRLAND_INSTANCE_SIGNATURE", sig)
                .args(["dispatch", "focuswindow", &format!("pid:{pid_str}")])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            if cmd.status().is_ok_and(|status| status.success()) {
                return Ok(());
            }
        }
    }

    if let Some(swaysock) = std::env::var_os("SWAYSOCK").filter(|v| !v.is_empty()) {
        if let Some(swaymsg) = find_executable_in_path("swaymsg") {
            let mut cmd = std::process::Command::new(swaymsg);
            crate::development::routing::scrub_external_command_env(&mut cmd);
            cmd.env("SWAYSOCK", swaysock)
                .args([format!("[pid={pid_str}]"), "focus".to_string()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            if cmd.status().is_ok_and(|status| status.success()) {
                return Ok(());
            }
        }
    }

    let display = crate::display::linux_environment();
    if display.iter().any(|(key, _)| *key == "DISPLAY") {
        if let Some(xdotool) = find_executable_in_path("xdotool") {
            let mut cmd = std::process::Command::new(xdotool);
            crate::development::routing::scrub_external_command_env(&mut cmd);
            cmd.env_remove("DISPLAY")
                .env_remove("WAYLAND_DISPLAY")
                .envs(display)
                .args(["search", "--pid", &pid_str, "windowactivate"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            if cmd.status().is_ok_and(|status| status.success()) {
                return Ok(());
            }
        }
    }

    Err("focus terminal: unable to activate Linux Rex client window".to_string())
}

/// Fallback launcher for `rex-rune` (an unofficial Linux Rex client).
/// Replace or extend this path with official Rex Linux client detection once available.
#[cfg(target_os = "linux")]
fn launch_rex_rune(
    server: Option<&str>,
    session_id: &str,
    block_id: Option<&str>,
) -> Result<(), String> {
    let binary = find_executable_in_path("rex-rune")
        .ok_or_else(|| "focus terminal: rex-rune is unavailable".to_string())?;
    let display = crate::display::linux_environment();
    if display.is_empty() {
        return Err(
            "focus terminal: no graphical display is available to open rex-rune".to_string(),
        );
    }
    let mut cmd = std::process::Command::new(binary);
    crate::development::routing::scrub_external_command_env(&mut cmd);
    cmd.env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .envs(display)
        .args(rex_rune_launch_args(server, session_id, block_id))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    crate::daemon::spawn::spawn_and_reap(&mut cmd)
        .map(|_| ())
        .map_err(|e| format!("focus terminal: failed to launch rex-rune: {e}"))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
enum SelectClientOutcome {
    Selected { pid: Option<u32> },
    RemoteControlDisabled { pid: Option<u32> },
    Unavailable,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn try_select_rex_session_in_client(
    rex_bin: &std::path::Path,
    server: Option<&str>,
    session_id: &str,
    window_id: Option<&str>,
    owner: Option<&str>,
) -> SelectClientOutcome {
    let mut clients = rex_command(rex_bin, server);
    clients.args(["client", "ls", "--json"]);
    let Ok(clients_out) = run_rex_command(clients, "client ls") else {
        return SelectClientOutcome::Unavailable;
    };
    let Some(client) =
        select_rex_local_client(&clients_out, current_rex_platform(), session_id, owner)
    else {
        return SelectClientOutcome::Unavailable;
    };
    let mut select = rex_command(rex_bin, server);
    select.args([
        "-C",
        &client.client_id,
        "do",
        "session.select",
        &format!("session_id={session_id}"),
    ]);
    if let Some(window_id) = window_id {
        select.arg(format!("window_id={window_id}"));
    }
    match run_rex_command(select, "session.select") {
        Ok(_) => SelectClientOutcome::Selected { pid: client.pid },
        Err(err) if is_rex_remote_control_disabled_error(&err) => {
            SelectClientOutcome::RemoteControlDisabled { pid: client.pid }
        }
        Err(_) => SelectClientOutcome::Unavailable,
    }
}

/// Best-effort switch of a running Rex client to the target session/tab without bringing
/// the app to the foreground. Silently no-ops if Rex Remote Control is off or no client is open.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn select_rex_session_in_background(
    rex_bin: &std::path::Path,
    server: Option<&str>,
    session_id: &str,
    window_id: Option<&str>,
    owner: Option<&str>,
) {
    let _ = try_select_rex_session_in_client(rex_bin, server, session_id, window_id, owner);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn focus_rex_session(
    rex_bin: &std::path::Path,
    server: Option<&str>,
    session_id: &str,
    window_id: Option<&str>,
    block_id: Option<&str>,
    owner: Option<&str>,
    require_exact_tab: bool,
) -> Result<(), String> {
    let (remote_control_disabled, client_pid) =
        match try_select_rex_session_in_client(rex_bin, server, session_id, window_id, owner) {
            SelectClientOutcome::Selected { pid } => {
                #[cfg(target_os = "macos")]
                {
                    let _ = (pid, block_id);
                    return activate_rex_app();
                }
                #[cfg(target_os = "linux")]
                {
                    let _ = (block_id, activate_linux_rex_window(pid));
                    return Ok(());
                }
            }
            SelectClientOutcome::RemoteControlDisabled { pid } => (true, pid),
            SelectClientOutcome::Unavailable => (false, None),
        };

    // Remote Control defaults to off in Rex clients, so `rex -C ... do session.select` is rejected.
    // When focusing a specific tab inside a multi-tab session, do NOT jump Rex to the front on
    // the wrong tab (which would also bury AskHuman's error banner behind Rex); return the typed
    // error immediately so the caller displays the hint in place.
    if require_exact_tab && remote_control_disabled && window_id.is_some() {
        let mut windows = rex_command(rex_bin, server);
        windows.args(["window", "ls", "-s", session_id, "--json"]);
        let multi_tab = run_rex_command(windows, "window ls")
            .ok()
            .and_then(|out| rex_session_window_count(&out))
            .is_some_and(|n| n > 1);
        if multi_tab {
            return Err(REX_REMOTE_CONTROL_REQUIRED.to_string());
        }
    }

    #[cfg(target_os = "macos")]
    {
        let _ = (client_pid, block_id);
        // Single-tab session or best-effort activation after creating a tab: bringing Rex to the
        // session via activation or AppleScript `show` is sufficient.
        let mut ls = rex_command(rex_bin, server);
        ls.args(["ls", "--json"]);
        if let Ok(ls_out) = run_rex_command(ls, "ls") {
            if rex_only_session_matches(&ls_out, session_id) {
                return activate_rex_app();
            }
        }
        if run_focus_script(&rex_show_session_script(session_id)).is_ok() {
            return Ok(());
        }
        activate_rex_app()
    }
    #[cfg(target_os = "linux")]
    {
        if remote_control_disabled {
            if let Ok(()) = activate_linux_rex_window(client_pid) {
                return Ok(());
            }
            if client_pid.is_some() {
                return Err("focus terminal: unable to activate Linux Rex client window".to_string());
            }
        }
        launch_rex_rune(server, session_id, block_id)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn focus_rex_terminal(
    pid: Option<u32>,
    prepared: Option<&serde_json::Value>,
) -> Result<(), String> {
    let Some(pid) = pid else {
        let target = prepared
            .and_then(|v| v["blockId"].as_str())
            .ok_or_else(|| "focus terminal: agent pid is unavailable".to_string())?;
        let server = prepared.and_then(|v| v["server"].as_str());
        return focus_rex_block(server, target);
    };
    let env = crate::agents::detect::find_process_env_with(pid, "REX_BLOCK")
        .ok_or_else(|| format!("focus terminal: REX_BLOCK is unavailable for process {pid}"))?;
    let block_id = env
        .get("REX_BLOCK")
        .ok_or_else(|| format!("focus terminal: REX_BLOCK is empty for process {pid}"))
        .and_then(|raw| validate_rex_arg(raw, "REX_BLOCK"))?;
    let server = match env
        .get("REX_SERVER")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(validate_rex_arg(raw, "REX_SERVER")?),
        None => None,
    };
    focus_rex_block(server, block_id)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn focus_rex_block(server: Option<&str>, block_id: &str) -> Result<(), String> {
    let rex_bin = crate::integrations::rex::resolve_binary()
        .unwrap_or_else(|| resolve_rex_binary(dirs::home_dir().as_deref()));

    let mut inspect = rex_command(&rex_bin, server);
    inspect.args(["block", "inspect", "-s", block_id, block_id, "--json"]);
    let inspect_out = run_rex_command(inspect, "block inspect")?;
    let location = parse_rex_block_inspect(&inspect_out)?;

    let mut focus = rex_command(&rex_bin, server);
    focus.args(["block", "focus", "-s", &location.session_id, block_id]);
    run_rex_command(focus, "block focus")?;

    focus_rex_session(
        &rex_bin,
        server,
        &location.session_id,
        location.window_id.as_deref(),
        Some(block_id),
        location.owner.as_deref(),
        true,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "123e4567-e89b-12d3-a456-426614174000";

    #[test]
    fn windows_identity_is_stable_and_rejects_untrusted_values() {
        assert_eq!(
            windows_terminal_identity(ID).unwrap(),
            (
                "askhuman-123e4567-e89b-12d3-a456-426614174000".to_string(),
                "AskHuman Agent [123e4567-e89b-12d3-a456-426614174000]".to_string()
            )
        );
        assert!(windows_terminal_identity("not-a-uuid").is_err());
    }

    #[test]
    fn window_selection_requires_exact_title_and_terminal_executable() {
        let title = windows_terminal_identity(ID).unwrap().1;
        let values = vec![
            WindowCandidate {
                handle: 1,
                title: format!("prefix {title}"),
                class_name: "CASCADIA_HOSTING_WINDOW_CLASS".into(),
                executable: Some(r"C:\Program Files\WindowsApps\WindowsTerminal.exe".into()),
                process_id: 10,
            },
            WindowCandidate {
                handle: 2,
                title: title.clone(),
                class_name: "Other".into(),
                executable: Some(r"C:\Windows\notepad.exe".into()),
                process_id: 20,
            },
            WindowCandidate {
                handle: 3,
                title: title.clone(),
                class_name: "CASCADIA_HOSTING_WINDOW_CLASS".into(),
                executable: Some(r"C:\Program Files\WindowsApps\WindowsTerminal.exe".into()),
                process_id: 30,
            },
        ];
        assert_eq!(
            select_registered_windows_terminal(&values, &title).unwrap(),
            3
        );
    }

    #[test]
    fn window_selection_fails_closed_for_missing_or_ambiguous_identity() {
        let title = windows_terminal_identity(ID).unwrap().1;
        let candidate = WindowCandidate {
            handle: 1,
            title: title.clone(),
            class_name: "CASCADIA_HOSTING_WINDOW_CLASS".into(),
            executable: Some(r"C:\WindowsTerminal.exe".into()),
            process_id: 10,
        };
        assert!(select_registered_windows_terminal(&[], &title).is_err());
        assert!(
            select_registered_windows_terminal(&[candidate.clone(), candidate], &title).is_err()
        );
    }

    #[test]
    fn console_host_selection_accepts_conhost_and_windows_terminal_and_rejects_other_apps() {
        let title = windows_terminal_identity(ID).unwrap().1;
        let conhost = WindowCandidate {
            handle: 11,
            title: title.clone(),
            class_name: "ConsoleWindowClass".into(),
            executable: Some(r"C:\Windows\System32\conhost.exe".into()),
            process_id: 100,
        };
        let wt = WindowCandidate {
            handle: 12,
            title: title.clone(),
            class_name: "CASCADIA_HOSTING_WINDOW_CLASS".into(),
            executable: Some(r"C:\Program Files\WindowsApps\WindowsTerminal.exe".into()),
            process_id: 200,
        };
        let notepad = WindowCandidate {
            handle: 13,
            title: title.clone(),
            class_name: "Notepad".into(),
            executable: Some(r"C:\Windows\notepad.exe".into()),
            process_id: 300,
        };
        assert_eq!(
            select_registered_console_host(&[notepad.clone(), conhost.clone()], &title).unwrap(),
            11
        );
        assert_eq!(
            select_registered_console_host(&[notepad, wt.clone()], &title).unwrap(),
            12
        );
        assert!(select_registered_console_host(&[conhost, wt], &title).is_err());
    }

    #[test]
    fn windows_registration_defaults_missing_host_to_windows_terminal() {
        let legacy: WindowsTerminalRegistration =
            serde_json::from_str(r#"{"launchId":"abc","handle":42,"processId":99}"#).unwrap();
        assert_eq!(legacy.host, WindowsTerminalHost::WindowsTerminal);

        let fallback = WindowsTerminalRegistration {
            launch_id: "abc".into(),
            handle: 42,
            process_id: 99,
            host: WindowsTerminalHost::ConsoleHost,
        };
        let json = serde_json::to_string(&fallback).unwrap();
        assert!(json.contains(r#""host":"console-host""#));
        let parsed: WindowsTerminalRegistration = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, fallback);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn apple_terminal_script_filters_non_terminal_windows_restores_minimized_and_exits_early() {
        let script = apple_terminal_script("/dev/ttys007");
        let class_guard = script
            .find("if class of w is window then")
            .expect("must guard non-TTWindow items before reading tabs");
        let tabs_loop = script
            .find("repeat with tb in tabs of w")
            .expect("must iterate window tabs");
        let restore_mini = script
            .find("if miniaturized of w then set miniaturized of w to false")
            .expect("must restore minimized windows before focusing");
        let frontmost = script
            .find("set frontmost of w to true")
            .expect("must bring matching window to front");
        assert!(script.contains(r#"set theTTY to "/dev/ttys007""#));
        assert!(class_guard < tabs_loop);
        assert!(restore_mini < frontmost);
        assert_eq!(script.matches("exit repeat").count(), 2);
        assert!(script.contains("if didFocus then exit repeat"));
        assert!(script.contains("if didFocus then activate"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn iterm2_script_exits_all_loops_after_matching_session() {
        let script = iterm2_script("/dev/ttys009");
        assert!(script.contains(r#"set theTTY to "/dev/ttys009""#));
        assert_eq!(script.matches("exit repeat").count(), 3);
        assert_eq!(script.matches("if didFocus then exit repeat").count(), 2);
        assert!(script.contains("if didFocus then activate"));
    }

    #[test]
    fn parse_rex_block_inspect_extracts_session_window_and_owner() {
        let raw = br#"{
            "session_id": "session:s1",
            "block": {
                "block_id": "block:b1",
                "window_id": "window:w1",
                "owner": "client:c1"
            }
        }"#;
        assert_eq!(
            parse_rex_block_inspect(raw).unwrap(),
            RexBlockLocation {
                session_id: "session:s1".into(),
                window_id: Some("window:w1".into()),
                owner: Some("client:c1".into()),
            }
        );
        assert!(parse_rex_block_inspect(br#"{"block":{}}"#).is_err());
    }

    #[test]
    fn select_rex_macos_client_prefers_owner_then_session_member_over_other_clients() {
        let raw = br#"{
            "clients": [
                {
                    "client_id": "client:cli",
                    "connection_state": "connected",
                    "info": { "kind": "cli", "platform": "macos" },
                    "principal": { "transport": "unix" },
                    "session_ids": ["session:s1"]
                },
                {
                    "client_id": "client:remote-app",
                    "connection_state": "connected",
                    "info": { "kind": "app", "platform": "macos" },
                    "principal": { "transport": "tcp" },
                    "session_ids": ["session:s1"]
                },
                {
                    "client_id": "client:other-local",
                    "connection_state": "connected",
                    "info": { "kind": "app", "platform": "macos" },
                    "principal": { "transport": "unix" },
                    "session_ids": ["session:s2"]
                },
                {
                    "client_id": "client:session-local",
                    "connection_state": "connected",
                    "info": { "kind": "app", "platform": "macos" },
                    "principal": { "transport": "unix" },
                    "session_ids": ["session:s1"]
                },
                {
                    "client_id": "client:owner-local",
                    "connection_state": "connected",
                    "info": { "kind": "app", "platform": "macos" },
                    "principal": { "transport": "unix" },
                    "session_ids": []
                }
            ]
        }"#;
        assert_eq!(
            select_rex_macos_client(raw, "session:s1", Some("client:owner-local")).as_deref(),
            Some("client:owner-local")
        );
        assert_eq!(
            select_rex_macos_client(raw, "session:s1", Some("client:missing")).as_deref(),
            Some("client:session-local")
        );
        assert_eq!(
            select_rex_macos_client(raw, "session:s3", None).as_deref(),
            Some("client:other-local")
        );
    }

    #[test]
    fn select_rex_local_client_selects_linux_rex_rune_and_extracts_pid() {
        let raw = br#"{
            "clients": [
                {
                    "client_id": "client:macos-app",
                    "connection_state": "connected",
                    "info": { "kind": "app", "platform": "macos", "name": "Rex" },
                    "principal": { "transport": "unix", "pid": 100 },
                    "session_ids": ["session:s1"]
                },
                {
                    "client_id": "client:cli",
                    "connection_state": "connected",
                    "info": { "kind": "cli", "platform": "linux", "name": "rex" },
                    "principal": { "transport": "unix", "pid": 200 },
                    "session_ids": ["session:s1"]
                },
                {
                    "client_id": "client:remote-linux",
                    "connection_state": "connected",
                    "info": { "kind": "app", "platform": "linux", "name": "Rex Rune" },
                    "principal": { "transport": "tcp", "pid": 300 },
                    "session_ids": ["session:s1"]
                },
                {
                    "client_id": "client:other-rune",
                    "connection_state": "connected",
                    "info": { "kind": "app", "platform": "linux", "name": "Rex Rune" },
                    "principal": { "transport": "unix", "pid": 4181 },
                    "session_ids": ["session:s2"]
                },
                {
                    "client_id": "client:session-rune",
                    "connection_state": "connected",
                    "info": { "kind": "app", "platform": "linux", "name": "Rex Rune" },
                    "principal": { "transport": "unix", "pid": 4182 },
                    "session_ids": ["session:s1"]
                },
                {
                    "client_id": "client:owner-rune",
                    "connection_state": "connected",
                    "info": { "kind": "app", "platform": "linux", "name": "Rex Rune" },
                    "principal": { "transport": "unix", "pid": 4183 },
                    "session_ids": []
                }
            ]
        }"#;
        assert_eq!(
            select_rex_local_client(raw, "linux", "session:s1", Some("client:owner-rune")),
            Some(LocalRexClient {
                client_id: "client:owner-rune".into(),
                pid: Some(4183),
            })
        );
        assert_eq!(
            select_rex_local_client(raw, "linux", "session:s1", Some("client:missing")),
            Some(LocalRexClient {
                client_id: "client:session-rune".into(),
                pid: Some(4182),
            })
        );
        assert_eq!(
            select_rex_local_client(raw, "linux", "session:s3", None),
            Some(LocalRexClient {
                client_id: "client:other-rune".into(),
                pid: Some(4181),
            })
        );
    }

    #[test]
    fn rex_rune_launch_args_includes_optional_endpoint_and_block() {
        assert_eq!(
            rex_rune_launch_args(None, "session:s1", None),
            vec!["--session", "session:s1"]
        );
        assert_eq!(
            rex_rune_launch_args(
                Some("unix:///run/user/1000/rex/server.sock"),
                "session:s1",
                Some("block:b1"),
            ),
            vec![
                "--endpoint",
                "unix:///run/user/1000/rex/server.sock",
                "--session",
                "session:s1",
                "--block",
                "block:b1",
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn resolve_hyprland_signature_prefers_env_and_falls_back_to_runtime_socket() {
        use std::os::unix::net::UnixListener;

        let dir = tempfile::tempdir().unwrap();
        let sig_dir = dir.path().join("hypr").join("instance-sig-1");
        std::fs::create_dir_all(&sig_dir).unwrap();
        let _listener = UnixListener::bind(sig_dir.join(".socket.sock")).unwrap();

        assert_eq!(
            resolve_hyprland_signature_in(Some("env-sig"), Some(dir.path())).as_deref(),
            Some("env-sig")
        );
        assert_eq!(
            resolve_hyprland_signature_in(None, Some(dir.path())).as_deref(),
            Some("instance-sig-1")
        );
        assert_eq!(resolve_hyprland_signature_in(Some(" "), None), None);
    }

    #[test]
    fn resolve_rex_binary_uses_only_trusted_default_install_path() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let default_rex = home.join(
            "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex",
        );
        std::fs::create_dir_all(default_rex.parent().unwrap()).unwrap();
        std::fs::write(&default_rex, b"").unwrap();

        assert_eq!(resolve_rex_binary(Some(&home)), default_rex);
        assert_eq!(
            resolve_rex_binary(Some(dir.path())),
            std::path::PathBuf::from("rex")
        );
    }

    #[test]
    fn validate_rex_arg_rejects_flag_injection_and_control_chars() {
        assert_eq!(
            validate_rex_arg("block:123", "REX_BLOCK").unwrap(),
            "block:123"
        );
        assert!(validate_rex_arg("", "REX_BLOCK").is_err());
        assert!(validate_rex_arg("-x", "REX_BLOCK").is_err());
        assert!(validate_rex_arg("--autostart=true", "REX_SERVER").is_err());
        assert!(validate_rex_arg("blk\nfoo", "REX_BLOCK").is_err());
    }

    #[test]
    fn rex_remote_control_error_and_window_count_are_detected() {
        assert!(is_rex_remote_control_disabled_error(
            "focus terminal: rex session.select failed: Error: Rex.app is not accepting actions. Turn on Remote Control in its Settings under General."
        ));
        assert!(!is_rex_remote_control_disabled_error(
            "focus terminal: rex session.select failed: connection refused"
        ));
        assert_eq!(
            rex_session_window_count(br#"{"windows":[{"window_id":"w1"},{"window_id":"w2"}]}"#),
            Some(2)
        );
        assert_eq!(rex_session_window_count(br#"{"windows":[]}"#), Some(0));
    }

    #[test]
    fn rex_only_session_matches_requires_exact_single_session() {
        let one = br#"{"sessions":[{"session_id":"session:s1","label":"a"}]}"#;
        let two = br#"{"sessions":[{"session_id":"session:s1"},{"session_id":"session:s2"}]}"#;
        assert!(rex_only_session_matches(one, "session:s1"));
        assert!(!rex_only_session_matches(one, "session:s2"));
        assert!(!rex_only_session_matches(two, "session:s1"));
        assert!(!rex_only_session_matches(b"{}", "session:s1"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn rex_show_session_script_matches_local_session_by_full_or_bare_id() {
        let script = rex_show_session_script("session:01a2444f-d9a4-7937-8f02-e39a6686a8a2");
        assert!(script.contains(r#"tell application id "com.superlogical.rex""#));
        assert!(
            script.contains(r#"set targetId to "session:01a2444f-d9a4-7937-8f02-e39a6686a8a2""#)
        );
        assert!(script.contains(r#"set bareId to "01a2444f-d9a4-7937-8f02-e39a6686a8a2""#));
        assert!(script.contains("remote of s is false"));
        assert!(script.contains("show s"));
    }
}
