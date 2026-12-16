//! UI review using the product's native window stack with local fixture data only.
#[cfg(target_os = "macos")]
#[allow(dead_code)]
#[path = "../src/app/popup_preview_geometry.rs"]
mod geometry;

#[cfg(target_os = "macos")]
const MIN_PREVIEW: f64 = 320.;

#[cfg(target_os = "macos")]
#[derive(Default)]
struct ReviewWindow {
    wide: Option<f64>,
    // Whether opening the attachment made the window wider. Closing gives that width back.
    opened: bool,
}

#[cfg(target_os = "macos")]
#[tauri::command]
fn review_attachment(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, std::sync::Mutex<ReviewWindow>>,
    open: bool,
    width: f64,
) -> tauri::Result<f64> {
    use geometry::Rect;
    use tauri::LogicalSize;
    let scale = window.scale_factor()?;
    let pos = window.outer_position()?.to_logical::<f64>(scale);
    let size = window.inner_size()?.to_logical::<f64>(scale);
    let mut state = state.lock().unwrap();
    let opened = std::mem::take(&mut state.opened);
    let Some(monitor) = window.current_monitor()? else {
        return Ok(size.width);
    };
    if let Some(wide) = state.wide.as_mut() {
        if !open && opened {
            *wide = width;
        }
        return Ok(size.width);
    }
    if window.is_fullscreen()? || window.is_maximized()? {
        return Ok(size.width);
    }
    let area = monitor.work_area();
    let work = Rect {
        x: f64::from(area.position.x) / scale,
        width: f64::from(area.size.width) / scale,
        ..Rect::default()
    };
    let target = if open {
        // The left edge never moves. The window grows by the preview when the screen can show at
        // least the smallest one, even if its right end then hangs off the screen. That is 320, or
        // a third of the preview when it is wider than 960 (`preview_growth` in
        // popup_inbox_geometry.rs, D134 and D146).
        let wanted = width.max(MIN_PREVIEW) + geometry::DIVIDER;
        let growth = wanted.min(work.width - size.width);
        let room = work.right() - pos.x - size.width;
        let shown = growth.min(room) - geometry::DIVIDER;
        let growth = if shown >= MIN_PREVIEW.max((growth - geometry::DIVIDER) / 3.) {
            growth
        } else {
            0.
        };
        state.opened = growth > 0.;
        size.width + growth
    } else if opened {
        width.min(work.width)
    } else {
        return Ok(size.width);
    };
    if target != size.width {
        window.set_size(LogicalSize::new(target, size.height))?;
    }
    Ok(target)
}

#[cfg(target_os = "macos")]
fn main() {
    use tauri::{
        menu::{Menu, MenuItem, Submenu},
        window::{Effect, EffectState, EffectsBuilder},
        LogicalPosition, LogicalSize, Manager, Theme, TitleBarStyle, WebviewUrl,
        WebviewWindowBuilder,
    };
    let mut context = tauri::generate_context!();
    context.config_mut().build.dev_url = Some("http://127.0.0.1:5196".parse().unwrap());
    tauri::Builder::default()
        .manage(std::sync::Mutex::new(ReviewWindow::default()))
        .invoke_handler(tauri::generate_handler![review_attachment])
        .setup(|app| {
            let menu = Menu::default(app.handle())?;
            let scenes = Submenu::new(app, "场景", true)?;
            for (id, label, key) in [
                ("scroll", "长文滚动", "1"),
                ("all", "同页作答", "2"),
                ("mixed", "留言与提问", "3"),
                ("file", "附件预览", "4"),
                ("one", "单条请求", "5"),
                ("empty", "处理完成", "6"),
                ("mini", "小窗", "7"),
                ("devices", "多设备收件箱", "8"),
                ("dark", "切换深浅色", "L"),
                ("narrow", "切换手机宽度", "M"),
                ("arrive", "模拟来信", "N"),
            ] {
                scenes.append(&MenuItem::with_id(
                    app,
                    id,
                    label,
                    true,
                    Some(format!("Cmd+Alt+{key}")),
                )?)?;
            }
            menu.insert(&scenes, 1)?;
            app.set_menu(menu)?;
            let url = "prototype/persistent-inbox.html?native&dark&scene=devices";
            let main = WebviewWindowBuilder::new(app, "review", WebviewUrl::App(url.into()))
                .title("AskHuman · 界面预览")
                .title_bar_style(TitleBarStyle::Overlay)
                .traffic_light_position(LogicalPosition::new(17., 27.))
                .hidden_title(true)
                .transparent(true)
                .theme(Some(Theme::Dark))
                .effects(
                    EffectsBuilder::new()
                        .effect(Effect::Sidebar)
                        .state(EffectState::Active)
                        .build(),
                )
                .inner_size(1090., 690.)
                .min_inner_size(320., 340.)
                .center()
                .build()?;
            main.set_focus()?;
            Ok(())
        })
        .on_menu_event(move |app, event| {
            let Some(window) = app.get_webview_window("review") else {
                return;
            };
            let id = event.id().as_ref();
            let target = match id {
                "narrow" => {
                    if let Ok(size) = window.inner_size() {
                        let current = size.to_logical::<f64>(window.scale_factor().unwrap_or(1.));
                        let state = app.state::<std::sync::Mutex<ReviewWindow>>();
                        let mut state = state.lock().unwrap();
                        let width = state.wide.take().unwrap_or_else(|| {
                            state.wide = Some(current.width);
                            390.
                        });
                        let _ = window.set_size(LogicalSize::new(width, current.height));
                    }
                    return;
                }
                "dark" => {
                    let theme = if window.theme().ok() == Some(Theme::Dark) {
                        Theme::Light
                    } else {
                        Theme::Dark
                    };
                    let _ = window.set_theme(Some(theme));
                    "#dark".to_owned()
                }
                "arrive" => "#arrive".to_owned(),
                "scroll" | "all" | "mixed" | "file" | "one" | "empty" | "mini" | "devices" => {
                    format!("[data-scene={id}]")
                }
                _ => return,
            };
            let _ = window.eval(format!("document.querySelector('{target}').click()"));
        })
        .run(context)
        .expect("inbox preview");
}

#[cfg(not(target_os = "macos"))]
fn main() {}
