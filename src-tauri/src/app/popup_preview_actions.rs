//! Original-file actions for the attachment panel menu (Popup and History), isolated from other
//! attachment entry points.
use tauri::AppHandle;
#[cfg(not(target_os = "macos"))]
use tauri::Emitter;
#[cfg(not(target_os = "macos"))]
use tauri::Manager;
#[cfg(not(target_os = "macos"))]
pub fn reveal(path: &str) -> Result<(), String> {
    use std::process::Command;
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut c = Command::new("explorer.exe");
        c.arg(format!("/select,{path}"));
        c
    };
    #[cfg(target_os = "linux")]
    let mut command = {
        let uri = reqwest::Url::from_file_path(path).map_err(|_| "invalid attachment path")?;
        let items = serde_json::to_string(&vec![uri.as_str()]).map_err(|e| e.to_string())?;
        let mut c = Command::new("gdbus");
        c.args([
            "call",
            "--session",
            "--dest",
            "org.freedesktop.FileManager1",
            "--object-path",
            "/org/freedesktop/FileManager1",
            "--method",
            "org.freedesktop.FileManager1.ShowItems",
        ]);
        c.arg(items).arg("");
        c
    };
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    let status = command.status().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("file manager could not reveal attachment".into())
    }
}
#[cfg(not(target_os = "macos"))]
pub fn menu(window: &tauri::Window, request_id: &str, index: usize) -> Result<(), String> {
    use tauri::menu::{ContextMenu, Menu, MenuItem};
    let lang = crate::i18n::Lang::current();
    let file = super::attachment_owner::file(window, request_id, index, true)?;
    let markdown = crate::attachment_markdown::supports(&file.path);
    let mut definitions = vec![
        (
            "open",
            crate::i18n::tr(
                lang,
                if markdown {
                    "menu.openOriginal"
                } else {
                    "menu.open"
                },
            )
            .to_owned(),
        ),
        (
            "preview",
            crate::i18n::tr(lang, "menu.quickLook").replace("{name}", &file.name),
        ),
        (
            "reveal",
            if matches!(lang, crate::i18n::Lang::Zh) {
                "在文件管理器中显示"
            } else if cfg!(target_os = "windows") {
                "Show in File Explorer"
            } else {
                "Show in file manager"
            }
            .to_owned(),
        ),
        ("copy", crate::i18n::tr(lang, "menu.copyPath").to_owned()),
    ];
    if markdown {
        definitions.insert(
            0,
            (
                "browser",
                crate::i18n::tr(lang, "menu.openBrowser").to_owned(),
            ),
        );
    }
    let menu = Menu::new(window).map_err(|e| e.to_string())?;
    for (action, text) in definitions {
        let item = MenuItem::with_id(
            window,
            format!("popup-preview:{request_id}:{index}:{action}"),
            text,
            true,
            None::<&str>,
        )
        .map_err(|e| e.to_string())?;
        menu.append(&item).map_err(|e| e.to_string())?;
    }
    // Retain the menu while its native context popup is open; a subsequent popup replaces it.
    let state = window.app_handle().state::<MenuOwner>();
    menu.popup(window.clone()).map_err(|e| e.to_string())?;
    *state.0.lock().unwrap() = Some(menu);
    Ok(())
}
#[cfg(not(target_os = "macos"))]
pub fn remote_menu(
    window: &tauri::Window,
    request_id: &str,
    index: usize,
    name: &str,
    available: bool,
    has_saved: bool,
) -> Result<(), String> {
    use tauri::menu::{ContextMenu, Menu, MenuItem};
    let lang = crate::i18n::Lang::current();
    let mut definitions = vec![
        (
            "download",
            crate::i18n::tr(lang, "menu.download").to_owned(),
            available,
        ),
        (
            "save_as",
            crate::i18n::tr(lang, "menu.saveAs").to_owned(),
            available,
        ),
        (
            "open",
            crate::i18n::tr(lang, "menu.open").to_owned(),
            available,
        ),
        (
            "preview",
            crate::i18n::tr(lang, "menu.quickLook").replace("{name}", name),
            true,
        ),
    ];
    if has_saved {
        definitions.push((
            "reveal",
            if matches!(lang, crate::i18n::Lang::Zh) {
                "在文件管理器中显示"
            } else if cfg!(target_os = "windows") {
                "Show in File Explorer"
            } else {
                "Show in file manager"
            }
            .to_owned(),
            true,
        ));
    }
    let menu = Menu::new(window).map_err(|e| e.to_string())?;
    for (action, text, enabled) in definitions {
        let item = MenuItem::with_id(
            window,
            format!("popup-preview-remote:{request_id}:{index}:{action}"),
            text,
            enabled,
            None::<&str>,
        )
        .map_err(|e| e.to_string())?;
        menu.append(&item).map_err(|e| e.to_string())?;
    }
    let state = window.app_handle().state::<MenuOwner>();
    menu.popup(window.clone()).map_err(|e| e.to_string())?;
    *state.0.lock().unwrap() = Some(menu);
    Ok(())
}
#[cfg(not(target_os = "macos"))]
#[derive(Default)]
pub struct MenuOwner(std::sync::Mutex<Option<tauri::menu::Menu<tauri::Wry>>>);
#[cfg(target_os = "macos")]
pub fn handle_menu(_: &AppHandle, _: &str) {}
#[cfg(not(target_os = "macos"))]
pub fn handle_menu(app: &AppHandle, id: &str) {
    if let Some(rest) = id.strip_prefix("popup-preview-remote:") {
        let mut parts = rest.rsplitn(3, ':');
        let (Some(action), Some(index), Some(request_id)) =
            (parts.next(), parts.next(), parts.next())
        else {
            return;
        };
        let Ok(index) = index.parse::<usize>() else {
            return;
        };
        let Some(window) = app
            .get_webview_window(super::attachment_owner::window_label(request_id))
            .map(|w| w.as_ref().window())
        else {
            return;
        };
        if !super::attachment_owner::is_remote(&window, request_id) {
            return;
        }
        let target = serde_json::json!({ "requestId": request_id, "index": index });
        if action == "preview" {
            let _ = window.emit("popup-preview-show", target);
            return;
        }
        let request_id = request_id.to_owned();
        let action = action.to_owned();
        tauri::async_runtime::spawn(async move {
            let res = match action.as_str() {
                "download" => crate::commands::run_remote_attachment_download(
                    window.clone(),
                    request_id.clone(),
                    index,
                )
                .await
                .map(|_| ()),
                "save_as" => crate::commands::run_remote_attachment_save_as(
                    window.clone(),
                    request_id.clone(),
                    index,
                )
                .await
                .map(|_| ()),
                "open" => crate::commands::run_remote_attachment_open(
                    window.clone(),
                    request_id.clone(),
                    index,
                )
                .await
                .map(|_| ()),
                "reveal" => {
                    crate::commands::run_remote_attachment_reveal_saved(
                        window.clone(),
                        request_id.clone(),
                        index,
                    )
                    .await
                }
                _ => Ok(()),
            };
            if let Err(err) = res {
                let _ = window.emit(
                    "popup-preview-action-failed",
                    serde_json::json!({
                        "requestId": request_id,
                        "index": index,
                        "reason": err,
                    }),
                );
            }
        });
        return;
    }
    let Some(id) = id.strip_prefix("popup-preview:") else {
        return;
    };
    let mut parts = id.rsplitn(3, ':');
    let (Some(action), Some(index), Some(request_id)) = (parts.next(), parts.next(), parts.next())
    else {
        return;
    };
    let Ok(index) = index.parse::<usize>() else {
        return;
    };
    // The owner id names the window: a History owner id (`history:<entry>`) keeps its colon,
    // because only the last two segments are split off above.
    let Some(window) = app
        .get_webview_window(super::attachment_owner::window_label(request_id))
        .map(|w| w.as_ref().window())
    else {
        return;
    };
    let Ok(file) = super::attachment_owner::file(&window, request_id, index, true) else {
        return;
    };
    let target = serde_json::json!({ "requestId": request_id, "index": index });
    match action {
        "browser" => {
            let _ = window.emit("popup-preview-open-browser", target);
        }
        "preview" => {
            let _ = window.emit("popup-preview-show", target);
        }
        "copy" => {
            let _ = window.emit("popup-preview-copy-path", target);
        }
        "open" => {
            let request_id = request_id.to_string();
            tauri::async_runtime::spawn(async move {
                if crate::commands::open_path(window.clone(), file.path, Some(request_id))
                    .await
                    .is_err()
                {
                    let _ = window.emit("popup-preview-action-failed", target);
                }
            });
        }
        "reveal" => {
            let path = file.path.clone();
            tauri::async_runtime::spawn_blocking(move || {
                if reveal(&path).is_err() {
                    let _ = window.emit("popup-preview-action-failed", target);
                }
            });
        }
        _ => {}
    }
}
