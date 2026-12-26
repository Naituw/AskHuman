//! macOS 原生右键菜单（NSMenu），组织/命名贴近 Finder，作用于 -f 附件胶囊。
//!
//! 菜单项（Finder 风格）：
//!   打开 / 打开方式 ▸（可打开该文件的应用列表，带图标；末尾「其他…」走系统选择器）
//!   ——
//!   快速查看「name」/ 在访达中显示
//!   ——
//!   拷贝「name」（文件入剪贴板）/ 拷贝路径
//!
//! 全程主线程（由 commands::show_attachment_menu 经 run_on_main_thread 保证）。
//! 实现以原生 NSMenu/NSWorkspace/NSPasteboard 为主，多数调用走 raw msg_send，
//! 仅菜单项的 target 用 define_class 定义（NSMenuItem.target 为弱引用，故弹出期间须持活）。

use crate::i18n::{tr, Lang};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject, NSObjectProtocol};
use objc2::{define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadMarker};
use objc2_foundation::{NSArray, NSPoint, NSString, NSURL};
use std::cell::RefCell;
use tauri::{AppHandle, Emitter, Manager};

// 菜单项 tag → 动作。100+ 表示「打开方式」中的第 N 个应用。
const TAG_OPEN: isize = 1;
const TAG_REVEAL: isize = 2;
const TAG_QUICKLOOK: isize = 3;
const TAG_COPY_FILE: isize = 4;
const TAG_COPY_PATH: isize = 5;
const TAG_OPEN_BROWSER: isize = 6;
const TAG_REMOTE_DOWNLOAD: isize = 10;
const TAG_REMOTE_SAVE_AS: isize = 11;
const TAG_REMOTE_OPEN: isize = 12;
const TAG_REMOTE_REVEAL_SAVED: isize = 13;
const TAG_REMOTE_COPY_FILE: isize = 14;
const TAG_OPEN_WITH_OTHER: isize = 99;
const TAG_APP_BASE: isize = 100;

const NS_MODAL_RESPONSE_OK: isize = 1;

struct Ivars {
    app: AppHandle,
    path: String,
    /// Owner id and index when the menu belongs to a preview panel attachment (Popup or History).
    owner: Option<(String, usize)>,
    /// True when the menu targets a remote Mac-to-Mac popup attachment.
    remote: bool,
    app_urls: RefCell<Vec<Retained<NSURL>>>,
}

/// The window an owner's menu was opened from.
fn owner_window(app: &AppHandle, owner_id: &str) -> Option<tauri::WebviewWindow> {
    app.get_webview_window(crate::app::attachment_owner::window_label(owner_id))
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "HILMenuTarget"]
    #[ivars = Ivars]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(menuAction:))]
        fn menu_action(&self, sender: *mut AnyObject) {
            let tag: isize = unsafe { msg_send![sender, tag] };
            unsafe { self.perform(tag) };
        }
    }
);

impl Target {
    fn new(
        app: AppHandle,
        path: String,
        owner: Option<(String, usize)>,
        remote: bool,
    ) -> Retained<Self> {
        let this = Self::alloc().set_ivars(Ivars {
            app,
            path,
            owner,
            remote,
            app_urls: RefCell::new(Vec::new()),
        });
        unsafe { msg_send![super(this), init] }
    }

    unsafe fn perform(&self, tag: isize) {
        if self.ivars().remote {
            self.perform_remote(tag);
            return;
        }
        let path = self.ivars().path.clone();
        if let Some((owner_id, index)) = &self.ivars().owner {
            let Some(window) =
                owner_window(&self.ivars().app, owner_id).map(|w| w.as_ref().window())
            else {
                return;
            };
            // The menu may outlive its attachment (the owner closed or the entry was deleted).
            if !crate::app::attachment_owner::file(&window, owner_id, *index, true)
                .is_ok_and(|file| file.path == path)
            {
                return;
            }
        }
        let ws = workspace();
        let url = file_url(&path);
        match tag {
            TAG_OPEN_BROWSER => {
                if let Some((owner_id, index)) = &self.ivars().owner {
                    if let Some(window) = owner_window(&self.ivars().app, owner_id) {
                        let _ = window.emit(
                            "popup-preview-open-browser",
                            serde_json::json!({ "requestId": owner_id, "index": index }),
                        );
                    }
                }
            }
            TAG_OPEN => {
                // Honor the same reveal-only safeguard as `commands::open_path` for executables/bundles.
                if crate::commands::is_executable_or_bundle_path(&path) {
                    let _ = reveal_file(&path);
                } else {
                    let _: bool = msg_send![ws, openURL: &*url];
                }
            }
            TAG_REVEAL => {
                let _ = reveal_file(&path);
            }
            TAG_QUICKLOOK => {
                if let Some((owner_id, index)) = &self.ivars().owner {
                    if let Some(window) =
                        owner_window(&self.ivars().app, owner_id).map(|w| w.as_ref().window())
                    {
                        let _ = window.emit(
                            "popup-preview-show",
                            serde_json::json!({ "requestId": owner_id, "index": index }),
                        );
                    }
                    return;
                }
                let win = self
                    .ivars()
                    .app
                    .get_webview_window("popup")
                    .and_then(|w| w.ns_window().ok())
                    .map(|p| p as usize)
                    .unwrap_or(0);
                crate::macos_quicklook::show(self.ivars().app.clone(), win, &[path], 0);
            }
            TAG_COPY_FILE => {
                let pb = general_pasteboard();
                let _: () = msg_send![pb, clearContents];
                let arr = NSArray::from_slice(&[&*url]);
                let _: bool = msg_send![pb, writeObjects: &*arr];
            }
            TAG_COPY_PATH => {
                let pb = general_pasteboard();
                let _: () = msg_send![pb, clearContents];
                let kind = NSString::from_str("public.utf8-plain-text");
                let types = NSArray::from_slice(&[&*kind]);
                let null: *mut AnyObject = std::ptr::null_mut();
                let _: isize = msg_send![pb, declareTypes: &*types, owner: null];
                let s = NSString::from_str(&path);
                let _: bool = msg_send![pb, setString: &*s, forType: &*kind];
            }
            TAG_OPEN_WITH_OTHER => self.open_with_other(),
            t if t >= TAG_APP_BASE => {
                let idx = (t - TAG_APP_BASE) as usize;
                let apps = self.ivars().app_urls.borrow();
                if let Some(app_url) = apps.get(idx) {
                    open_with(&path, app_url);
                }
            }
            _ => {}
        }
    }

    fn perform_remote(&self, tag: isize) {
        let Some((owner_id, index)) = self.ivars().owner.clone() else {
            return;
        };
        let Some(window) = owner_window(&self.ivars().app, &owner_id).map(|w| w.as_ref().window())
        else {
            return;
        };
        if !crate::app::attachment_owner::is_remote(&window, &owner_id) {
            return;
        }
        if tag == TAG_QUICKLOOK {
            let _ = window.emit(
                "popup-preview-show",
                serde_json::json!({ "requestId": owner_id, "index": index }),
            );
            return;
        }
        tauri::async_runtime::spawn(async move {
            let res = match tag {
                TAG_REMOTE_DOWNLOAD => crate::commands::run_remote_attachment_download(
                    window.clone(),
                    owner_id.clone(),
                    index,
                )
                .await
                .map(|_| ()),
                TAG_REMOTE_SAVE_AS => crate::commands::run_remote_attachment_save_as(
                    window.clone(),
                    owner_id.clone(),
                    index,
                )
                .await
                .map(|_| ()),
                TAG_REMOTE_OPEN => crate::commands::run_remote_attachment_open(
                    window.clone(),
                    owner_id.clone(),
                    index,
                )
                .await
                .map(|_| ()),
                TAG_REMOTE_REVEAL_SAVED => {
                    crate::commands::run_remote_attachment_reveal_saved(
                        window.clone(),
                        owner_id.clone(),
                        index,
                    )
                    .await
                }
                TAG_REMOTE_COPY_FILE => crate::commands::run_remote_attachment_copy_file(
                    window.clone(),
                    owner_id.clone(),
                    index,
                )
                .await
                .map(|_| ()),
                _ => Ok(()),
            };
            if let Err(err) = res {
                let _ = window.emit(
                    "popup-preview-action-failed",
                    serde_json::json!({
                        "requestId": owner_id,
                        "index": index,
                        "reason": err,
                    }),
                );
            }
        });
    }

    /// 「其他…」：弹系统选择器（限定 /Applications 下的 .app）选应用打开。
    unsafe fn open_with_other(&self) {
        let panel_cls = match AnyClass::get(c"NSOpenPanel") {
            Some(c) => c,
            None => return,
        };
        let panel: *mut AnyObject = msg_send![panel_cls, openPanel];
        let _: () = msg_send![panel, setCanChooseFiles: true];
        let _: () = msg_send![panel, setCanChooseDirectories: false];
        let _: () = msg_send![panel, setAllowsMultipleSelection: false];
        let apps_dir = file_url("/Applications");
        let _: () = msg_send![panel, setDirectoryURL: &*apps_dir];
        let exts = NSString::from_str("app");
        let types = NSArray::from_slice(&[&*exts]);
        let _: () = msg_send![panel, setAllowedFileTypes: &*types];
        let resp: isize = msg_send![panel, runModal];
        if resp != NS_MODAL_RESPONSE_OK {
            return;
        }
        let urls: *mut AnyObject = msg_send![panel, URLs];
        let count: usize = msg_send![urls, count];
        if count == 0 {
            return;
        }
        let app_url: *mut NSURL = msg_send![urls, objectAtIndex: 0usize];
        let app_url = Retained::retain(app_url).unwrap();
        open_with(&self.ivars().path, &app_url);
    }
}

fn workspace() -> *mut AnyObject {
    unsafe {
        let cls = AnyClass::get(c"NSWorkspace").expect("NSWorkspace");
        msg_send![cls, sharedWorkspace]
    }
}

fn general_pasteboard() -> *mut AnyObject {
    unsafe {
        let cls = AnyClass::get(c"NSPasteboard").expect("NSPasteboard");
        msg_send![cls, generalPasteboard]
    }
}

fn file_url(path: &str) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(path))
}

/// Open a local snapshot using the application's HTTPS association, on the AppKit thread.
pub fn open_in_browser(path: &std::path::Path) -> Result<(), String> {
    if MainThreadMarker::new().is_none() {
        return Err("browser launch requires the main thread".into());
    }
    unsafe {
        let protocol = NSURL::URLWithString(&NSString::from_str("https://example.invalid"))
            .ok_or("invalid browser scheme")?;
        let ws = workspace();
        let browser: *mut NSURL = msg_send![ws, URLForApplicationToOpenURL: &*protocol];
        let browser = Retained::retain(browser).ok_or("no default browser is configured")?;
        let app_path: *mut NSString = msg_send![&*browser, path];
        if app_path.is_null() {
            return Err("default browser path is unavailable".into());
        }
        let file = NSString::from_str(path.to_str().ok_or("invalid preview path")?);
        let opened: bool = msg_send![ws, openFile: &*file, withApplication: app_path];
        if opened {
            Ok(())
        } else {
            Err("default browser could not open the preview".into())
        }
    }
}

/// Reveal the original file through the same native API as the attachment menu.
pub fn reveal_file(path: &str) -> Result<(), String> {
    if MainThreadMarker::new().is_none() {
        return Err("file reveal requires the main thread".into());
    }
    if !std::path::Path::new(path).exists() {
        return Err("attachment no longer exists".into());
    }
    unsafe {
        let url = file_url(path);
        let arr = NSArray::from_slice(&[&*url]);
        let _: () = msg_send![workspace(), activateFileViewerSelectingURLs: &*arr];
    }
    Ok(())
}

/// Write a local file URL onto the system general pasteboard on the AppKit main thread.
pub fn copy_file_to_pasteboard(path: &str) -> Result<(), String> {
    if MainThreadMarker::new().is_none() {
        return Err("copying a file requires the main thread".into());
    }
    if !std::path::Path::new(path).is_file() {
        return Err("attachment no longer exists".into());
    }
    unsafe {
        let pb = general_pasteboard();
        let url = file_url(path);
        let _: () = msg_send![pb, clearContents];
        let arr = NSArray::from_slice(&[&*url]);
        let ok: bool = msg_send![pb, writeObjects: &*arr];
        if ok {
            Ok(())
        } else {
            Err("pasteboard refused the file".into())
        }
    }
}

/// 用指定应用打开文件（采用稳定的 openFile:withApplication:）。
unsafe fn open_with(path: &str, app_url: &NSURL) {
    let ws = workspace();
    let app_path: *mut NSString = msg_send![app_url, path];
    if app_path.is_null() {
        return;
    }
    let file = NSString::from_str(path);
    let _: bool = msg_send![ws, openFile: &*file, withApplication: app_path];
}

/// 取文件的「可打开应用」列表（macOS 12+：URLsForApplicationsToOpenURL:）。
unsafe fn apps_for_file(path: &str) -> Vec<Retained<NSURL>> {
    let ws = workspace();
    let url = file_url(path);
    let arr: *mut AnyObject = msg_send![ws, URLsForApplicationsToOpenURL: &*url];
    if arr.is_null() {
        return Vec::new();
    }
    let count: usize = msg_send![arr, count];
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let u: *mut NSURL = msg_send![arr, objectAtIndex: i];
        if !u.is_null() {
            if let Some(r) = Retained::retain(u) {
                out.push(r);
            }
        }
    }
    out
}

/// 应用 URL 的显示名（去掉 .app 后缀的 bundle 名）。
unsafe fn app_display_name(app_url: &NSURL, lang: Lang) -> String {
    let last: *mut NSString = msg_send![app_url, lastPathComponent];
    if last.is_null() {
        return tr(lang, "menu.appFallback").to_string();
    }
    let name = (*last).to_string();
    name.strip_suffix(".app").unwrap_or(&name).to_string()
}

/// 应用图标（16×16）作为菜单项左侧小图标。
unsafe fn app_icon_16(app_url: &NSURL) -> *mut AnyObject {
    let ws = workspace();
    let p: *mut NSString = msg_send![app_url, path];
    if p.is_null() {
        return std::ptr::null_mut();
    }
    let icon: *mut AnyObject = msg_send![ws, iconForFile: p];
    if icon.is_null() {
        return icon;
    }
    let size = objc2_foundation::NSSize::new(16.0, 16.0);
    let _: () = msg_send![icon, setSize: size];
    icon
}

unsafe fn new_menu() -> Retained<AnyObject> {
    let cls = AnyClass::get(c"NSMenu").expect("NSMenu");
    let m: *mut AnyObject = msg_send![cls, alloc];
    let m: *mut AnyObject = msg_send![m, init];
    let menu = Retained::from_raw(m).expect("NSMenu init returned null");
    let _: () = msg_send![&*menu, setAutoenablesItems: false];
    menu
}

unsafe fn add_item(
    menu: &AnyObject,
    title: &str,
    tag: isize,
    target: &Target,
) -> Retained<AnyObject> {
    let cls = AnyClass::get(c"NSMenuItem").expect("NSMenuItem");
    let item: *mut AnyObject = msg_send![cls, alloc];
    let t = NSString::from_str(title);
    let empty = NSString::from_str("");
    let item: *mut AnyObject =
        msg_send![item, initWithTitle: &*t, action: sel!(menuAction:), keyEquivalent: &*empty];
    let item = Retained::from_raw(item).expect("NSMenuItem init returned null");
    let _: () = msg_send![&*item, setTag: tag];
    let target_obj: *const Target = target;
    let _: () = msg_send![&*item, setTarget: target_obj];
    let _: () = msg_send![&*item, setEnabled: true];
    let _: () = msg_send![menu, addItem: &*item];
    item
}

unsafe fn add_separator(menu: &AnyObject) {
    let cls = AnyClass::get(c"NSMenuItem").expect("NSMenuItem");
    let sep: *mut AnyObject = msg_send![cls, separatorItem];
    let _: () = msg_send![menu, addItem: sep];
}

fn basename(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

/// 构建并弹出附件的右键菜单。
pub fn show(app: AppHandle, path: String) {
    show_context(app, path, None);
}
/// Menu for an attachment shown in a preview panel; `owner_id` selects the Popup or History window.
pub fn show_attachment(app: AppHandle, path: String, owner_id: String, index: usize) {
    show_context(app, path, Some((owner_id, index)));
}
fn show_context(app: AppHandle, path: String, owner: Option<(String, usize)>) {
    if MainThreadMarker::new().is_none() {
        return;
    }
    let lang = Lang::current();
    let markdown = owner.is_some() && crate::attachment_markdown::supports(&path);
    let name = basename(&path);
    let owner_ns_window = owner
        .as_ref()
        .and_then(|(id, _)| owner_window(&app, id))
        .and_then(|w| w.ns_window().ok());
    let target = Target::new(app, path.clone(), owner, false);

    unsafe {
        let menu = new_menu();

        // 打开
        if markdown {
            add_item(
                &menu,
                tr(lang, "menu.openBrowser"),
                TAG_OPEN_BROWSER,
                &target,
            );
        }
        add_item(
            &menu,
            tr(
                lang,
                if markdown {
                    "menu.openOriginal"
                } else {
                    "menu.open"
                },
            ),
            TAG_OPEN,
            &target,
        );

        // 打开方式 ▸
        let apps = apps_for_file(&path);
        let submenu = new_menu();
        for (i, app_url) in apps.iter().enumerate() {
            let item = add_item(
                &submenu,
                &app_display_name(app_url, lang),
                TAG_APP_BASE + i as isize,
                &target,
            );
            let icon = app_icon_16(app_url);
            if !icon.is_null() {
                let _: () = msg_send![&*item, setImage: icon];
            }
        }
        if !apps.is_empty() {
            add_separator(&submenu);
        }
        add_item(
            &submenu,
            tr(lang, "menu.other"),
            TAG_OPEN_WITH_OTHER,
            &target,
        );
        *target.ivars().app_urls.borrow_mut() = apps;

        let cls = AnyClass::get(c"NSMenuItem").expect("NSMenuItem");
        let ow_item: *mut AnyObject = msg_send![cls, alloc];
        let ow_title = NSString::from_str(tr(lang, "menu.openWith"));
        let empty = NSString::from_str("");
        let null: *mut AnyObject = std::ptr::null_mut();
        let ow_item: *mut AnyObject =
            msg_send![ow_item, initWithTitle: &*ow_title, action: null, keyEquivalent: &*empty];
        let ow_item = Retained::from_raw(ow_item).expect("NSMenuItem init returned null");
        let _: () = msg_send![&*ow_item, setSubmenu: &*submenu];
        let _: () = msg_send![&*menu, addItem: &*ow_item];

        add_separator(&menu);
        add_item(
            &menu,
            &tr(lang, "menu.quickLook").replace("{name}", &name),
            TAG_QUICKLOOK,
            &target,
        );
        add_item(&menu, tr(lang, "menu.revealInFinder"), TAG_REVEAL, &target);

        add_separator(&menu);
        add_item(
            &menu,
            &tr(lang, "menu.copyFile").replace("{name}", &name),
            TAG_COPY_FILE,
            &target,
        );
        add_item(&menu, tr(lang, "menu.copyPath"), TAG_COPY_PATH, &target);

        // Associate panel menus with their invoking window, including keyboard activation.
        let event_cls = AnyClass::get(c"NSEvent").expect("NSEvent");
        let mut loc: NSPoint = msg_send![event_cls, mouseLocation];
        let nil_item: *mut AnyObject = std::ptr::null_mut();
        let mut view: *mut AnyObject = std::ptr::null_mut();
        if let Some(window) = owner_ns_window {
            let window = window as *mut AnyObject;
            view = msg_send![window, contentView];
            if !view.is_null() {
                loc = msg_send![window, convertPointFromScreen: loc];
                let nil_view: *mut AnyObject = std::ptr::null_mut();
                loc = msg_send![view, convertPoint: loc, fromView: nil_view];
            }
        }
        let _: bool =
            msg_send![&*menu, popUpMenuPositioningItem: nil_item, atLocation: loc, inView: view];
    }
    // target 在此前一直被栈持有；popUp 为模态，动作在返回前同步执行完。
    drop(target);
}

/// Native macOS context menu for a remote Mac-to-Mac popup attachment.
pub fn show_remote_attachment(
    app: AppHandle,
    owner_id: String,
    index: usize,
    name: String,
    available: bool,
    has_saved: bool,
) {
    if MainThreadMarker::new().is_none() {
        return;
    }
    let lang = Lang::current();
    let owner_ns_window = owner_window(&app, &owner_id).and_then(|w| w.ns_window().ok());
    let target = Target::new(app, String::new(), Some((owner_id, index)), true);

    unsafe {
        let menu = new_menu();

        let dl = add_item(
            &menu,
            tr(lang, "menu.download"),
            TAG_REMOTE_DOWNLOAD,
            &target,
        );
        let _: () = msg_send![&*dl, setEnabled: available];
        let save = add_item(&menu, tr(lang, "menu.saveAs"), TAG_REMOTE_SAVE_AS, &target);
        let _: () = msg_send![&*save, setEnabled: available];

        add_separator(&menu);
        let open = add_item(&menu, tr(lang, "menu.open"), TAG_REMOTE_OPEN, &target);
        let _: () = msg_send![&*open, setEnabled: available];
        add_item(
            &menu,
            &tr(lang, "menu.quickLook").replace("{name}", &name),
            TAG_QUICKLOOK,
            &target,
        );
        if has_saved {
            add_item(
                &menu,
                tr(lang, "menu.revealInFinder"),
                TAG_REMOTE_REVEAL_SAVED,
                &target,
            );
        }

        add_separator(&menu);
        let copy = add_item(
            &menu,
            &tr(lang, "menu.copyFile").replace("{name}", &name),
            TAG_REMOTE_COPY_FILE,
            &target,
        );
        let _: () = msg_send![&*copy, setEnabled: available];

        let event_cls = AnyClass::get(c"NSEvent").expect("NSEvent");
        let mut loc: NSPoint = msg_send![event_cls, mouseLocation];
        let nil_item: *mut AnyObject = std::ptr::null_mut();
        let mut view: *mut AnyObject = std::ptr::null_mut();
        if let Some(window) = owner_ns_window {
            let window = window as *mut AnyObject;
            view = msg_send![window, contentView];
            if !view.is_null() {
                loc = msg_send![window, convertPointFromScreen: loc];
                let nil_view: *mut AnyObject = std::ptr::null_mut();
                loc = msg_send![view, convertPoint: loc, fromView: nil_view];
            }
        }
        let _: bool =
            msg_send![&*menu, popUpMenuPositioningItem: nil_item, atLocation: loc, inView: view];
    }
    drop(target);
}
