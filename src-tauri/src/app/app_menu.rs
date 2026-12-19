//! The macOS application menu: the menus along the top-left of the screen while one of AskHuman's
//! windows is frontmost.
//!
//! An app that sets no menu gets Tauri's default one, which knows nothing of AskHuman: no Settings,
//! no way to the other windows. This module replaces it with the same menus (same items, same order,
//! so Edit, Close Window and Full Screen behave as before) worded in the interface language, plus
//! the entries a user looks for there:
//!
//! - the app menu gains "Check for Updates…" and "Settings…" (⌘,);
//! - the Window menu gains the app's own windows: "Open AskHuman" (the persistent window, only
//!   while that mode is on, as in the menu bar icon's menu), History, Todos and Agents.
//!
//! Every GUI process (popup, inbox, menu bar host, standalone windows) is its own NSApplication with
//! its own menu bar, so each one installs the same menu. A click does what the matching button inside
//! the windows does (`commands::open_*`, `client::open_inbox`), so an entry behaves the same whichever
//! process shows it. The menu bar icon's own menu is a different thing and lives in `gui_host`.
//!
//! Language and window mode follow config changes. Only the persistent Popup Host contributes
//! the live Float on Top checkmark.
//!
//! Only macOS has an application menu; elsewhere every entry point here does nothing.

#[cfg(target_os = "macos")]
pub use imp::{attach, handle_event, refresh, refresh_from_general, refresh_pin};

#[cfg(not(target_os = "macos"))]
pub use other::{attach, handle_event, refresh, refresh_from_general, refresh_pin};

#[cfg(not(target_os = "macos"))]
mod other {
    use crate::i18n::Lang;
    use tauri::{AppHandle, Builder, Wry};

    pub fn attach(
        builder: Builder<Wry>,
        _lang: Lang,
        _persistent: bool,
        _pin_state: Option<bool>,
    ) -> Builder<Wry> {
        builder
    }

    pub fn handle_event(_app: &AppHandle, _id: &str) -> bool {
        false
    }

    pub fn refresh(_app: &AppHandle, _lang: Lang, _persistent: bool) {}

    pub fn refresh_pin(_app: &AppHandle, _pin_state: Option<bool>) {}

    pub fn refresh_from_general(_app: &AppHandle, _general: &serde_json::Value) {}
}

#[cfg(target_os = "macos")]
mod imp {
    use crate::i18n::{tr, Lang};
    use std::sync::Mutex;
    use tauri::menu::{
        AboutMetadata, CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu,
        HELP_SUBMENU_ID, WINDOW_SUBMENU_ID,
    };
    use tauri::{AppHandle, Builder, Manager, Runtime, Wry};

    /// The settings address "Check for Updates…" opens: the update group of the About page, with the
    /// action that makes the page run a check as a click on its "Check" button would.
    const CHECK_UPDATE_ADDRESS: &str = "about#about-version#check";

    /// What a custom entry does when clicked.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Action {
        Settings,
        CheckUpdate,
        FloatOnTop,
        OpenInbox,
        History,
        Todos,
        Agents,
    }

    impl Action {
        const ALL: [Action; 7] = [
            Action::Settings,
            Action::CheckUpdate,
            Action::FloatOnTop,
            Action::OpenInbox,
            Action::History,
            Action::Todos,
            Action::Agents,
        ];

        /// These ids must stay distinct from tray menu ids, which reach the same handler.
        fn id(self) -> &'static str {
            match self {
                Action::Settings => "app_menu.settings",
                Action::CheckUpdate => "app_menu.check_update",
                Action::FloatOnTop => "app-menu.float-on-top",
                Action::OpenInbox => "app_menu.open_inbox",
                Action::History => "app_menu.history",
                Action::Todos => "app_menu.todos",
                Action::Agents => "app_menu.agents",
            }
        }

        fn from_id(id: &str) -> Option<Action> {
            Action::ALL.into_iter().find(|action| action.id() == id)
        }
    }

    /// The items the system supplies behaviour for; only their wording is ours.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Native {
        About,
        Services,
        Hide,
        HideOthers,
        Quit,
        CloseWindow,
        Undo,
        Redo,
        Cut,
        Copy,
        Paste,
        SelectAll,
        Fullscreen,
        Minimize,
        Zoom,
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Item {
        Action {
            action: Action,
            label: String,
            accelerator: Option<&'static str>,
        },
        Check {
            action: Action,
            label: String,
            checked: bool,
        },
        Native {
            kind: Native,
            label: String,
        },
        Separator,
    }

    /// Which menu of the bar a submenu is. The Window and Help menus carry the ids Tauri looks for,
    /// so macOS fills the first with the open windows and puts its search field into the second.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Kind {
        App,
        File,
        Edit,
        View,
        Window,
        Help,
    }

    #[derive(Debug, PartialEq, Eq)]
    struct Section {
        kind: Kind,
        title: String,
        items: Vec<Item>,
    }

    /// The menu bar, as data. `app` is the product name that the app menu and its items carry.
    fn spec(lang: Lang, persistent: bool, pin_state: Option<bool>, app: &str) -> Vec<Section> {
        let text = |key: &'static str| tr(lang, key).replace("{app}", app);
        let native = |kind: Native, key: &'static str| Item::Native {
            kind,
            label: text(key),
        };
        let custom =
            |action: Action, key: &'static str, accelerator: Option<&'static str>| Item::Action {
                action,
                label: text(key),
                accelerator,
            };

        let mut windows = vec![
            native(Native::Minimize, "appMenu.minimize"),
            native(Native::Zoom, "appMenu.zoom"),
            Item::Separator,
        ];
        if let Some(checked) = pin_state {
            windows.push(Item::Check {
                action: Action::FloatOnTop,
                label: text("appMenu.floatOnTop"),
                checked,
            });
        }
        if persistent {
            windows.push(custom(Action::OpenInbox, "appMenu.openInbox", None));
        }
        windows.extend([
            custom(Action::History, "appMenu.history", None),
            custom(Action::Todos, "appMenu.todos", None),
            custom(Action::Agents, "appMenu.agents", None),
            Item::Separator,
            native(Native::CloseWindow, "appMenu.closeWindow"),
        ]);

        vec![
            Section {
                kind: Kind::App,
                title: app.to_owned(),
                items: vec![
                    native(Native::About, "appMenu.about"),
                    custom(Action::CheckUpdate, "appMenu.checkUpdate", None),
                    Item::Separator,
                    custom(Action::Settings, "appMenu.settings", Some("CmdOrCtrl+,")),
                    Item::Separator,
                    native(Native::Services, "appMenu.services"),
                    Item::Separator,
                    native(Native::Hide, "appMenu.hide"),
                    native(Native::HideOthers, "appMenu.hideOthers"),
                    Item::Separator,
                    native(Native::Quit, "appMenu.quit"),
                ],
            },
            Section {
                kind: Kind::File,
                title: text("appMenu.file"),
                items: vec![native(Native::CloseWindow, "appMenu.closeWindow")],
            },
            Section {
                kind: Kind::Edit,
                title: text("appMenu.edit"),
                items: vec![
                    native(Native::Undo, "appMenu.undo"),
                    native(Native::Redo, "appMenu.redo"),
                    Item::Separator,
                    native(Native::Cut, "appMenu.cut"),
                    native(Native::Copy, "appMenu.copy"),
                    native(Native::Paste, "appMenu.paste"),
                    native(Native::SelectAll, "appMenu.selectAll"),
                ],
            },
            Section {
                kind: Kind::View,
                title: text("appMenu.view"),
                items: vec![native(Native::Fullscreen, "appMenu.fullscreen")],
            },
            Section {
                kind: Kind::Window,
                title: text("appMenu.window"),
                items: windows,
            },
            Section {
                kind: Kind::Help,
                title: text("appMenu.help"),
                items: Vec::new(),
            },
        ]
    }

    /// The inputs to the menu for this process.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Key {
        lang: Lang,
        persistent: bool,
        pin_state: Option<bool>,
    }

    impl Key {
        /// This key with whatever a config-change broadcast says about the two settings; what it
        /// leaves out stays as it was.
        fn merged(self, general: &serde_json::Value) -> Key {
            Key {
                lang: general
                    .get("language")
                    .and_then(serde_json::Value::as_str)
                    .map(Lang::resolve)
                    .unwrap_or(self.lang),
                persistent: general
                    .get("newWindowDesign")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(self.persistent),
                // A preference change can precede the actual host switch by a whole round.
                pin_state: self.pin_state,
            }
        }
    }

    /// What this process's menu bar was last built from. One process has one menu bar.
    static INSTALLED: Mutex<Option<Key>> = Mutex::new(None);

    /// Record `next` as installed and say whether the menu has to be rebuilt for it.
    fn changes(installed: &mut Option<Key>, next: Key) -> bool {
        if *installed == Some(next) {
            return false;
        }
        *installed = Some(next);
        true
    }

    fn build<R: Runtime>(app: &AppHandle<R>, key: Key) -> tauri::Result<Menu<R>> {
        let package = app.package_info();
        let config = app.config();
        let about = AboutMetadata {
            name: Some(package.name.clone()),
            version: Some(package.version.to_string()),
            copyright: config.bundle.copyright.clone(),
            authors: config
                .bundle
                .publisher
                .clone()
                .map(|publisher| vec![publisher]),
            ..Default::default()
        };

        let mut submenus = Vec::new();
        for menu in spec(key.lang, key.persistent, key.pin_state, &package.name) {
            let submenu = match menu.kind {
                Kind::Window => Submenu::<R>::with_id(app, WINDOW_SUBMENU_ID, &menu.title, true),
                Kind::Help => Submenu::<R>::with_id(app, HELP_SUBMENU_ID, &menu.title, true),
                _ => Submenu::<R>::new(app, &menu.title, true),
            }?;
            for item in &menu.items {
                match item {
                    Item::Separator => submenu.append(&PredefinedMenuItem::separator(app)?)?,
                    Item::Action {
                        action,
                        label,
                        accelerator,
                    } => submenu.append(&MenuItem::with_id(
                        app,
                        action.id(),
                        label,
                        true,
                        *accelerator,
                    )?)?,
                    Item::Check {
                        action,
                        label,
                        checked,
                    } => submenu.append(&CheckMenuItem::with_id(
                        app,
                        action.id(),
                        label,
                        true,
                        *checked,
                        None::<&str>,
                    )?)?,
                    Item::Native { kind, label } => {
                        let label = Some(label.as_str());
                        let item = match kind {
                            Native::About => {
                                PredefinedMenuItem::about(app, label, Some(about.clone()))
                            }
                            Native::Services => PredefinedMenuItem::services(app, label),
                            Native::Hide => PredefinedMenuItem::hide(app, label),
                            Native::HideOthers => PredefinedMenuItem::hide_others(app, label),
                            Native::Quit => PredefinedMenuItem::quit(app, label),
                            Native::CloseWindow => PredefinedMenuItem::close_window(app, label),
                            Native::Undo => PredefinedMenuItem::undo(app, label),
                            Native::Redo => PredefinedMenuItem::redo(app, label),
                            Native::Cut => PredefinedMenuItem::cut(app, label),
                            Native::Copy => PredefinedMenuItem::copy(app, label),
                            Native::Paste => PredefinedMenuItem::paste(app, label),
                            Native::SelectAll => PredefinedMenuItem::select_all(app, label),
                            Native::Fullscreen => PredefinedMenuItem::fullscreen(app, label),
                            Native::Minimize => PredefinedMenuItem::minimize(app, label),
                            Native::Zoom => PredefinedMenuItem::maximize(app, label),
                        }?;
                        submenu.append(&item)?
                    }
                }
            }
            submenus.push(submenu);
        }
        let items: Vec<&dyn IsMenuItem<R>> = submenus
            .iter()
            .map(|submenu| submenu as &dyn IsMenuItem<R>)
            .collect();
        Menu::with_items(app, &items)
    }

    /// Install the menu while the app is built. Should it fail to build, the app keeps Tauri's
    /// default menu rather than none.
    pub fn attach(
        builder: Builder<Wry>,
        lang: Lang,
        persistent: bool,
        pin_state: Option<bool>,
    ) -> Builder<Wry> {
        let key = Key {
            lang,
            persistent,
            pin_state,
        };
        builder.menu(move |app| {
            *INSTALLED.lock().unwrap() = Some(key);
            build(app, key).or_else(|_| Menu::default(app))
        })
    }

    /// Run the entry a click chose. False when `id` is not one of this menu's entries.
    pub fn handle_event(app: &AppHandle, id: &str) -> bool {
        let Some(action) = Action::from_id(id) else {
            return false;
        };
        run(app.clone(), action);
        true
    }

    /// The same open paths the windows' own buttons use, so each entry behaves alike in every process.
    fn run(app: AppHandle, action: Action) {
        use crate::commands::{open_settings, route_open_window, route_open_window_as_left};
        use crate::gui_host::WindowKind;
        match action {
            Action::Settings => {
                let _ = open_settings(app, None);
            }
            Action::CheckUpdate => {
                let _ = open_settings(app, Some(CHECK_UPDATE_ADDRESS.to_owned()));
            }
            Action::FloatOnTop => {
                if let Some(inbox) = app.try_state::<crate::app::popup_inbox::Inbox>() {
                    inbox.toggle_inbox_pin(&app);
                }
            }
            Action::OpenInbox => {
                tauri::async_runtime::spawn(crate::client::open_inbox());
            }
            // Neutral open: focus without resetting when already open, or start on the default overview.
            Action::History => route_open_window_as_left(app, WindowKind::History),
            Action::Todos => route_open_window_as_left(app, WindowKind::Todos),
            Action::Agents => route_open_window(app, WindowKind::Agents, false, None, None, None),
        }
    }

    /// The GUI Host has no inbox window to pin.
    pub fn refresh(app: &AppHandle, lang: Lang, persistent: bool) {
        install(
            app,
            Key {
                lang,
                persistent,
                pin_state: None,
            },
        );
    }

    pub fn refresh_pin(app: &AppHandle, pin_state: Option<bool>) {
        let Some(current) = *INSTALLED.lock().unwrap() else {
            return;
        };
        install(
            app,
            Key {
                pin_state,
                ..current
            },
        );
    }

    /// `refresh` for the `general` object of a config-change broadcast.
    pub fn refresh_from_general(app: &AppHandle, general: &serde_json::Value) {
        let Some(current) = *INSTALLED.lock().unwrap() else {
            return;
        };
        install(app, current.merged(general));
    }

    fn install(app: &AppHandle, key: Key) {
        if !changes(&mut INSTALLED.lock().unwrap(), key) {
            return;
        }
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let installed = build(&handle, key).and_then(|menu| handle.set_menu(menu));
            if installed.is_err() {
                // Let the next change try again rather than believe a menu that never went in.
                *INSTALLED.lock().unwrap() = None;
            }
        });
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn titles(menus: &[Section]) -> Vec<&str> {
            menus.iter().map(|menu| menu.title.as_str()).collect()
        }

        fn menu(menus: &[Section], kind: Kind) -> &Section {
            menus.iter().find(|menu| menu.kind == kind).unwrap()
        }

        /// The label and, for custom entries, the action of every item, separators as `None`.
        fn entries(menu: &Section) -> Vec<Option<(&str, Option<Action>)>> {
            menu.items
                .iter()
                .map(|item| match item {
                    Item::Separator => None,
                    Item::Native { label, .. } => Some((label.as_str(), None)),
                    Item::Action { action, label, .. } | Item::Check { action, label, .. } => {
                        Some((label.as_str(), Some(*action)))
                    }
                })
                .collect()
        }

        #[test]
        fn the_bar_keeps_the_default_menus_in_the_default_order() {
            let menus = spec(Lang::En, true, None, "AskHuman");
            assert_eq!(
                titles(&menus),
                ["AskHuman", "File", "Edit", "View", "Window", "Help"]
            );
            let menus = spec(Lang::Zh, true, None, "AskHuman");
            assert_eq!(
                titles(&menus),
                ["AskHuman", "文件", "编辑", "显示", "窗口", "帮助"]
            );
        }

        #[test]
        fn the_app_menu_has_settings_and_update_check_between_the_system_items() {
            let menus = spec(Lang::Zh, false, None, "AskHuman");
            assert_eq!(
                entries(menu(&menus, Kind::App)),
                [
                    Some(("关于 AskHuman", None)),
                    Some(("检查更新…", Some(Action::CheckUpdate))),
                    None,
                    Some(("设置…", Some(Action::Settings))),
                    None,
                    Some(("服务", None)),
                    None,
                    Some(("隐藏 AskHuman", None)),
                    Some(("隐藏其他", None)),
                    None,
                    Some(("退出 AskHuman", None)),
                ]
            );
        }

        #[test]
        fn settings_alone_has_a_shortcut() {
            let menus = spec(Lang::En, true, None, "AskHuman");
            let shortcuts: Vec<_> = menus
                .iter()
                .flat_map(|menu| &menu.items)
                .filter_map(|item| match item {
                    Item::Action {
                        action,
                        accelerator: Some(accelerator),
                        ..
                    } => Some((*action, *accelerator)),
                    _ => None,
                })
                .collect();
            assert_eq!(shortcuts, [(Action::Settings, "CmdOrCtrl+,")]);
        }

        #[test]
        fn the_window_menu_lists_the_apps_windows_between_the_system_items() {
            let menus = spec(Lang::Zh, true, None, "AskHuman");
            assert_eq!(
                entries(menu(&menus, Kind::Window)),
                [
                    Some(("最小化", None)),
                    Some(("缩放", None)),
                    None,
                    Some(("打开 AskHuman", Some(Action::OpenInbox))),
                    Some(("历史记录", Some(Action::History))),
                    Some(("待办", Some(Action::Todos))),
                    Some(("Agent", Some(Action::Agents))),
                    None,
                    Some(("关闭窗口", None)),
                ]
            );
            let menus = spec(Lang::En, true, None, "AskHuman");
            let labels: Vec<_> = entries(menu(&menus, Kind::Window))
                .into_iter()
                .flatten()
                .map(|(label, _)| label)
                .collect();
            assert_eq!(
                labels,
                [
                    "Minimize",
                    "Zoom",
                    "Open AskHuman",
                    "History",
                    "Todos",
                    "Agents",
                    "Close Window"
                ]
            );
        }

        #[test]
        fn only_the_live_persistent_popup_has_a_float_on_top_checkmark() {
            assert_eq!(Action::FloatOnTop.id(), "app-menu.float-on-top");
            for (lang, label) in [(Lang::En, "Float on Top"), (Lang::Zh, "置顶显示")] {
                for checked in [false, true] {
                    let menus = spec(lang, true, Some(checked), "AskHuman");
                    let items = &menu(&menus, Kind::Window).items;
                    assert_eq!(
                        items[3],
                        Item::Check {
                            action: Action::FloatOnTop,
                            label: label.to_owned(),
                            checked,
                        }
                    );
                    assert!(matches!(
                        items[4],
                        Item::Action {
                            action: Action::OpenInbox,
                            ..
                        }
                    ));
                }
                for persistent in [false, true] {
                    let menus = spec(lang, persistent, None, "AskHuman");
                    assert!(!menu(&menus, Kind::Window)
                        .items
                        .iter()
                        .any(|item| matches!(item, Item::Check { .. })));
                }
            }
        }

        #[test]
        fn open_askhuman_is_offered_only_with_the_persistent_window() {
            for lang in [Lang::En, Lang::Zh] {
                let has = |persistent| {
                    spec(lang, persistent, None, "AskHuman")
                        .iter()
                        .flat_map(|menu| &menu.items)
                        .any(|item| {
                            matches!(
                                item,
                                Item::Action {
                                    action: Action::OpenInbox,
                                    ..
                                }
                            )
                        })
                };
                assert!(has(true));
                assert!(!has(false));
            }
        }

        #[test]
        fn the_edit_menu_keeps_every_default_item() {
            let menus = spec(Lang::En, false, None, "AskHuman");
            let kinds: Vec<_> = menu(&menus, Kind::Edit)
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::Native { kind, .. } => Some(*kind),
                    _ => None,
                })
                .collect();
            assert_eq!(
                kinds,
                [
                    Native::Undo,
                    Native::Redo,
                    Native::Cut,
                    Native::Copy,
                    Native::Paste,
                    Native::SelectAll
                ]
            );
        }

        #[test]
        fn every_label_is_worded_in_both_languages() {
            // `tr` hands back the key itself for one it does not know.
            for lang in [Lang::En, Lang::Zh] {
                for menu in spec(lang, true, Some(false), "AskHuman") {
                    assert!(!menu.title.starts_with("appMenu."), "{:?}", menu.title);
                    for item in &menu.items {
                        match item {
                            Item::Action { label, .. }
                            | Item::Check { label, .. }
                            | Item::Native { label, .. } => {
                                assert!(!label.is_empty() && !label.starts_with("appMenu."));
                                assert!(!label.contains("{app}"), "{label}");
                            }
                            Item::Separator => {}
                        }
                    }
                }
            }
        }

        #[test]
        fn the_product_name_goes_into_the_items_that_name_it() {
            let menus = spec(Lang::En, false, None, "AskHuman Dev");
            let app = menu(&menus, Kind::App);
            assert_eq!(app.title, "AskHuman Dev");
            let labels: Vec<_> = entries(app).into_iter().flatten().map(|e| e.0).collect();
            assert!(labels.contains(&"About AskHuman Dev"));
            assert!(labels.contains(&"Hide AskHuman Dev"));
            assert!(labels.contains(&"Quit AskHuman Dev"));
        }

        #[test]
        fn a_click_finds_its_action_by_id_and_nothing_else() {
            for action in Action::ALL {
                assert_eq!(Action::from_id(action.id()), Some(action));
            }
            let ids: std::collections::HashSet<_> =
                Action::ALL.iter().map(|action| action.id()).collect();
            assert_eq!(ids.len(), Action::ALL.len());
            // The ids of the menu bar icon's menu reach the same handler and must stay its own.
            for tray in [
                "open_settings",
                "open_history",
                "open_todos",
                "open_agents",
                "open_inbox",
                "check_update",
                "quit",
                "",
            ] {
                assert_eq!(Action::from_id(tray), None, "{tray}");
            }
        }

        #[test]
        fn each_action_is_offered_exactly_once_with_the_persistent_window_on() {
            let menus = spec(Lang::En, true, Some(false), "AskHuman");
            let offered: Vec<_> = menus
                .iter()
                .flat_map(|menu| &menu.items)
                .filter_map(|item| match item {
                    Item::Action { action, .. } | Item::Check { action, .. } => Some(*action),
                    _ => None,
                })
                .collect();
            let distinct: std::collections::HashSet<_> = offered.iter().copied().collect();
            assert_eq!(distinct.len(), offered.len());
            assert_eq!(distinct, Action::ALL.into_iter().collect());
        }

        #[test]
        fn a_broadcast_changes_only_what_it_names() {
            let key = Key {
                lang: Lang::En,
                persistent: false,
                pin_state: None,
            };
            let merged =
                key.merged(&serde_json::json!({ "language": "zh", "newWindowDesign": true }));
            assert_eq!(
                merged,
                Key {
                    lang: Lang::Zh,
                    persistent: true,
                    pin_state: None,
                }
            );
            assert_eq!(key.merged(&serde_json::json!({ "theme": "dark" })), key);
            assert_eq!(
                key.merged(&serde_json::json!({ "newWindowDesign": true })),
                Key {
                    lang: Lang::En,
                    persistent: true,
                    pin_state: None,
                }
            );
            // A value of the wrong type is not a change.
            assert_eq!(
                key.merged(&serde_json::json!({ "language": 3, "newWindowDesign": "yes" })),
                key
            );
        }

        #[test]
        fn the_menu_is_rebuilt_only_when_a_setting_it_depends_on_changed() {
            let en = Key {
                lang: Lang::En,
                persistent: false,
                pin_state: None,
            };
            let mut installed = None;
            assert!(changes(&mut installed, en));
            assert!(!changes(&mut installed, en));
            let zh = Key {
                lang: Lang::Zh,
                ..en
            };
            assert!(changes(&mut installed, zh));
            assert!(!changes(&mut installed, zh));
            assert!(changes(
                &mut installed,
                Key {
                    persistent: true,
                    ..zh
                }
            ));
            let pinned = Key {
                persistent: true,
                pin_state: Some(true),
                ..zh
            };
            assert!(changes(&mut installed, pinned));
            assert_eq!(
                pinned
                    .merged(&serde_json::json!({"language": "en"}))
                    .pin_state,
                Some(true)
            );
            assert!(changes(
                &mut installed,
                Key {
                    pin_state: Some(false),
                    ..pinned
                }
            ));
            assert!(changes(&mut installed, en));
        }
    }
}
