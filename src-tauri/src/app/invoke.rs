//! Tauri IPC command routing.
//!
//! Keep each generated handler in a separate non-inlined function. A single handler containing
//! every command makes LLVM reserve stack space for the largest command future on every invoke.
//! That exhausts the Windows UI thread's default stack while WebView2 is still on the call stack.

use tauri::ipc::Invoke;
use tauri::Wry;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Group {
    Development,
    Core,
    Integration,
    Channel,
    History,
    Todo,
    Task,
    Update,
    Setup,
}

pub(super) fn handle(invoke: Invoke<Wry>) -> bool {
    match group_for(invoke.message.command()) {
        Group::Development => development(invoke),
        Group::Setup => setup(invoke),
        Group::Core => core(invoke),
        Group::Integration => integration(invoke),
        Group::Channel => channel(invoke),
        Group::History => history(invoke),
        Group::Todo => todo(invoke),
        Group::Task => task(invoke),
        Group::Update => update(invoke),
    }
}

fn group_for(command: &str) -> Group {
    if command.starts_with("development_") {
        Group::Development
    } else if command.starts_with("setup_")
        || matches!(
            command,
            "open_setup" | "popup_setup_hint" | "popup_setup_hint_dismiss"
        )
    {
        Group::Setup
    } else if command.starts_with("todos_")
        || command.starts_with("todo_sync_")
        || matches!(command, "todo_attachment_thumbnail" | "open_todos")
    {
        Group::Todo
    } else if command.starts_with("codex_desktop")
        || command == "codex_launch_status"
        || command == "cursor_launch_status"
        || command == "antigravity_launch_status"
        || command == "dsh_launch_status"
        || command.starts_with("new_task_")
        || command.starts_with("fork_task_")
        || matches!(
            command,
            "open_new_task" | "open_fork_task" | "open_console_target" | "project_key_of"
        )
    {
        Group::Task
    } else if command.starts_with("update_")
        || matches!(command, "get_app_version" | "restart_settings")
    {
        Group::Update
    } else if command.starts_with("history_")
        || command.starts_with("agents_")
        || command.starts_with("console_")
        || command.starts_with("interject_")
        || matches!(
            command,
            "open_history"
                | "focus_request"
                | "get_history"
                | "get_history_projects"
                | "trim_history"
                | "delete_history_entries"
                | "clear_all_history"
                | "resolve_history_session_titles"
                | "resolve_history_title_timelines"
                | "session_title_timeline"
                | "search_session_titles"
                | "open_history_session"
                | "clear_session_title_history"
        )
    {
        Group::History
    } else if (command.ends_with("_test") && command != "agent_launch_command_test")
        || command.starts_with("ios_")
        || command.contains("_detect_")
        || matches!(
            command,
            "detect_cancel" | "channel_health" | "settings_channel_health"
        )
    {
        Group::Channel
    } else if command.starts_with("agent_")
        || command.starts_with("cursor_desktop_")
        || command == "antigravity_desktop"
        || command.starts_with("mcp_")
        || matches!(
            command,
            "permission_rules_panel"
                | "save_collaboration_style"
                | "save_agent_collaboration_settings"
                | "save_session_title_settings"
                | "collaboration_style_defaults"
                | "focus_agent_terminal"
        )
    {
        Group::Integration
    } else {
        Group::Core
    }
}

#[inline(never)]
fn development(invoke: Invoke<Wry>) -> bool {
    let handler: fn(Invoke<Wry>) -> bool = tauri::generate_handler![
        crate::development::workbench::development_status,
        crate::development::workbench::development_set_delivery,
        crate::development::workbench::development_prepare_profile,
        crate::development::workbench::development_start_session,
        crate::development::workbench::development_open_window,
        crate::development::workbench::development_open_system_settings,
    ];
    handler(invoke)
}

/// The setup wizard (docs/specs/onboarding.md): its own handler keeps the Agent scan and apply
/// futures out of `core`'s stack frame.
#[inline(never)]
fn setup(invoke: Invoke<Wry>) -> bool {
    let handler: fn(Invoke<Wry>) -> bool = tauri::generate_handler![
        crate::onboarding::commands::setup_status,
        crate::onboarding::commands::setup_agents_scan,
        crate::onboarding::commands::setup_env_check,
        crate::onboarding::commands::setup_apply_agents,
        crate::onboarding::commands::setup_channel_status,
        crate::onboarding::commands::setup_skip,
        crate::onboarding::commands::setup_finish,
        crate::onboarding::commands::setup_login_item_enable,
        crate::onboarding::commands::setup_probe_start,
        crate::onboarding::commands::setup_probe_cancel,
        crate::onboarding::commands::open_setup,
        crate::onboarding::commands::popup_setup_hint,
        crate::onboarding::commands::popup_setup_hint_dismiss,
    ];
    handler(invoke)
}

#[inline(never)]
fn core(invoke: Invoke<Wry>) -> bool {
    let handler: fn(Invoke<Wry>) -> bool = tauri::generate_handler![
        crate::commands::popup_init,
        crate::commands::popup_agent_info,
        crate::commands::popup_project_info,
        crate::commands::popup_open_terminal,
        crate::app::popup_title::popup_set_session_title,
        crate::commands::open_inbox,
        crate::app::inbox_window::popup_workspace,
        crate::app::macos_notify::inbox_notification_status,
        crate::app::macos_notify::inbox_notification_request_permission,
        crate::app::macos_notify::inbox_notification_open_settings,
        crate::app::macos_titlebar_drag::macos_titlebar_drag_rects,
        crate::app::inbox_flight::popup_flight_covered,
        crate::commands::popup_inbox_init,
        crate::commands::popup_inbox_rows,
        crate::commands::popup_inbox_activate,
        crate::commands::popup_inbox_idle,
        crate::commands::popup_inbox_layout,
        crate::commands::popup_inbox_resize_sidebar,
        crate::commands::popup_inbox_resize_preview,
        crate::commands::popup_inbox_commit,
        crate::commands::popup_inbox_finish,
        crate::commands::popup_inbox_draft,
        crate::commands::popup_draft_claim,
        crate::commands::popup_inbox_reload,
        crate::commands::popup_inbox_reload_commit,
        crate::commands::popup_reload_draft_take,
        crate::commands::popup_remote_seen,
        crate::commands::popup_remote_dismiss,
        crate::commands::popup_remote_retry_body,
        crate::commands::popup_remote_todos_get,
        crate::commands::popup_remote_todo_op,
        crate::commands::popup_remote_todos_project,
        crate::commands::popup_remote_todos_open,
        crate::commands::popup_session_history,
        crate::commands::popup_remote_history_link,
        crate::commands::popup_app_active,
        crate::commands::enrich_permission_diff,
        crate::commands::perf_mark,
        crate::commands::popup_agent_terminal,
        crate::commands::popup_agent_resolved,
        crate::commands::popup_show_window,
        crate::app::desktop_connection::desktop_v7_connect,
        crate::app::desktop_connection::desktop_v7_disconnect,
        crate::app::desktop_connection::desktop_v7_send,
        crate::app::desktop_connection::desktop_v7_upload_files,
        crate::commands::open_target_window,
        crate::commands::submit_popup,
        crate::commands::away_end,
        crate::commands::away_apply,
        crate::commands::away_cached,
        crate::commands::capsule_init,
        crate::commands::capsule_resize,
        crate::commands::capsule_dismiss_welcome,
        crate::commands::capsule_focus_waiting,
        crate::commands::open_history_channel,
        crate::commands::submit_confirm_action,
        crate::commands::confirm_popup_ready,
        crate::commands::cancel_popup,
        crate::commands::open_path,
        crate::commands::open_terminal_path,
        crate::commands::popup_preview_layout,
        crate::commands::popup_preview_prepare,
        crate::commands::popup_preview_read,
        crate::commands::popup_preview_open_browser,
        crate::commands::popup_preview_native,
        crate::commands::popup_preview_find,
        crate::commands::popup_preview_cancel_read,
        crate::commands::popup_preview_thumbnail,
        crate::commands::popup_preview_reveal,
        crate::commands::popup_preview_menu,
        crate::commands::popup_preview_link,
        crate::commands::popup_remote_document_image,
        crate::commands::popup_remote_cached_image,
        crate::commands::popup_remote_attachment_states,
        crate::commands::popup_remote_attachment_fetch,
        crate::commands::popup_remote_attachment_download,
        crate::commands::popup_remote_attachment_save_as,
        crate::commands::popup_remote_attachment_open,
        crate::commands::popup_remote_attachment_reveal_saved,
        crate::commands::preview_attachments,
        crate::commands::read_image_data_url,
        crate::commands::attachments_exist,
        crate::popup_drop::popup_drop_read_image,
        crate::popup_drop::popup_drop_log,
        crate::local_image::local_image_create_scope,
        crate::commands::local_image_prepare,
        crate::local_image::local_image_release_scope,
        crate::local_image::local_image_release_asset,
        crate::html_sandbox::html_sandbox_register,
        crate::html_sandbox::html_sandbox_release,
        crate::commands::file_icon_data_url,
        crate::commands::show_attachment_menu,
        crate::commands::get_settings,
        crate::commands::get_settings_fast,
        crate::commands::get_settings_secret_presence,
        crate::commands::quick_reply_defaults,
        crate::commands::save_settings,
        crate::preferences_sync::preference_sync,
        crate::commands::get_prompt,
        crate::commands::open_test_popup,
        crate::commands::popup_sound_support,
        crate::commands::play_popup_sound,
        crate::commands::set_theme,
        crate::commands::open_settings,
        crate::commands::open_agent_console,
        crate::commands::apply_window_effect,
        crate::commands::start_speech,
        crate::commands::stop_speech,
        crate::commands::flush_speech,
        crate::commands::speech_available,
        crate::commands::popup_update_state,
        crate::commands::session_marks_load,
        crate::commands::session_marks_remote_load,
        crate::commands::session_edit_mark,
        crate::commands::session_edit_title,
        crate::commands::collab_detach_session,
        crate::commands::collab_close_session,
        crate::commands::collab_adopt_session,
        crate::commands::collab_promote_supervised_request,
        crate::commands::collab_read_supervisor_inbox,
        crate::commands::session_title_pinned,
    ];
    handler(invoke)
}

#[inline(never)]
fn integration(invoke: Invoke<Wry>) -> bool {
    let handler: fn(Invoke<Wry>) -> bool = tauri::generate_handler![
        crate::commands::permission_rules_panel,
        crate::commands::agent_task_workspaces,
        crate::commands::agent_task_workspace_add,
        crate::commands::agent_task_workspace_pin,
        crate::commands::agent_task_workspace_hide,
        crate::commands::agent_task_workspace_forget,
        crate::commands::agent_task_readiness,
        crate::commands::agent_launch_command_inspect,
        crate::commands::agent_launch_command_test,
        crate::commands::agent_task_cursor_plan,
        crate::commands::agent_task_terminal_status,
        crate::commands::agent_task_test_terminal,
        crate::commands::save_collaboration_style,
        crate::commands::save_agent_collaboration_settings,
        crate::commands::save_session_title_settings,
        crate::commands::collaboration_style_defaults,
        crate::commands::cursor_desktop_status,
        crate::commands::antigravity_desktop,
        crate::commands::agent_rule_reveal,
        crate::commands::agent_rule_open,
        crate::commands::agent_mode_status,
        crate::commands::agent_mode_set,
        crate::commands::agent_mode_update,
        crate::commands::agent_mode_update_artifact,
        crate::commands::agent_profile_add,
        crate::commands::agent_profile_set_enabled,
        crate::commands::agent_profile_remove,
        crate::commands::agent_profile_sync,
        crate::commands::agent_profile_dismiss_discovered,
        crate::commands::agent_profile_reveal,
        crate::commands::agent_permission_set,
        crate::commands::agent_stop_set,
        crate::commands::agent_delegated_set,
        crate::commands::agent_ask_question_set,
        crate::commands::mcp_config_reveal,
        crate::commands::mcp_config_open,
        crate::commands::mcp_command_path,
        crate::commands::agent_hook_reveal,
        crate::commands::agent_hook_open,
        crate::commands::agent_lifecycle_install,
        crate::commands::agent_lifecycle_uninstall,
        crate::commands::focus_agent_terminal,
        crate::commands::agent_force_idle,
        crate::commands::agent_ref_states,
        crate::commands::agent_mention_list,
    ];
    handler(invoke)
}

#[inline(never)]
fn channel(invoke: Invoke<Wry>) -> bool {
    let handler: fn(Invoke<Wry>) -> bool = tauri::generate_handler![
        crate::commands::telegram_test,
        crate::commands::ios_op,
        crate::commands::ios_test,
        crate::commands::ios_default_relay_url,
        crate::commands::ios_connection_export,
        crate::commands::ios_connection_import,
        crate::commands::ios_pair_qr,
        crate::commands::dingtalk_test,
        crate::commands::dingtalk_detect_prepare,
        crate::commands::dingtalk_detect_wait,
        crate::commands::feishu_test,
        crate::commands::feishu_detect_prepare,
        crate::commands::feishu_detect_wait,
        crate::commands::slack_test,
        crate::commands::slack_detect_prepare,
        crate::commands::slack_detect_wait,
        crate::commands::detect_cancel,
        crate::commands::channel_health,
        crate::commands::settings_channel_health,
    ];
    handler(invoke)
}

#[inline(never)]
fn history(invoke: Invoke<Wry>) -> bool {
    let handler: fn(Invoke<Wry>) -> bool = tauri::generate_handler![
        crate::commands::interject_init,
        crate::commands::interject_submit,
        crate::commands::interject_cancel,
        crate::commands::interject_clear,
        crate::commands::open_history,
        crate::commands::history_init,
        crate::commands::agents_init,
        crate::commands::agents_start_subscription,
        crate::commands::agents_focus,
        crate::commands::focus_request,
        crate::commands::interject_append,
        crate::commands::agents_message,
        crate::commands::interject_peek,
        crate::commands::console_transcript,
        crate::commands::console_diff_stat,
        crate::commands::console_diff_file,
        crate::commands::console_stage,
        crate::commands::get_history,
        crate::commands::get_history_projects,
        crate::commands::history_list,
        crate::commands::history_search,
        crate::commands::history_entry,
        crate::commands::history_count,
        crate::commands::trim_history,
        crate::commands::delete_history_entries,
        crate::commands::clear_all_history,
        crate::commands::resolve_history_session_titles,
        crate::commands::resolve_history_title_timelines,
        crate::commands::session_title_timeline,
        crate::commands::search_session_titles,
        crate::commands::clear_session_title_history,
        crate::commands::open_history_session,
    ];
    handler(invoke)
}

#[inline(never)]
fn todo(invoke: Invoke<Wry>) -> bool {
    let handler: fn(Invoke<Wry>) -> bool = tauri::generate_handler![
        crate::commands::todos_list,
        crate::commands::todos_add,
        crate::commands::todos_update,
        crate::commands::todos_update_attachments,
        crate::commands::todos_attach_pasted_images,
        crate::commands::todo_attachment_thumbnail,
        crate::commands::todos_remove,
        crate::commands::todos_complete,
        crate::commands::todos_release_claim,
        crate::commands::todos_set_reminder_only,
        crate::commands::todos_note,
        crate::commands::todos_answer,
        crate::commands::todos_thread_remove,
        crate::commands::todos_ref_states,
        crate::commands::todos_get_ref,
        crate::commands::todos_clear,
        crate::commands::todos_reorder,
        crate::commands::todos_history,
        crate::commands::todos_restore,
        crate::commands::todos_history_clear,
        crate::commands::todos_init,
        crate::commands::todos_projects,
        crate::commands::todos_projects_enriched,
        crate::commands::todos_all_pending,
        crate::todo_sync::commands::todo_sync_status,
        crate::todo_sync::commands::todo_sync_history_count,
        crate::todo_sync::commands::todo_sync_projects,
        crate::todo_sync::commands::todo_sync_project_details,
        crate::todo_sync::commands::todo_sync_remove_project,
        crate::todo_sync::commands::todo_sync_enable,
        crate::todo_sync::commands::todo_sync_disable,
        crate::todo_sync::commands::todo_sync_now,
        crate::todo_sync::commands::todo_sync_touch,
        crate::todo_sync::commands::todo_sync_clear_cloud,
        crate::todo_sync::commands::todo_sync_restart_from_local,
        crate::todo_sync::commands::todo_sync_resume,
        crate::todo_sync::commands::todo_sync_repair,
        crate::todo_sync::commands::todo_sync_open_login_items,
        crate::commands::open_todos,
    ];
    handler(invoke)
}

#[inline(never)]
fn task(invoke: Invoke<Wry>) -> bool {
    let handler: fn(Invoke<Wry>) -> bool = tauri::generate_handler![
        crate::commands::open_new_task,
        crate::commands::open_fork_task,
        crate::commands::open_console_target,
        crate::commands::new_task_init,
        crate::commands::new_task_projects,
        crate::commands::new_task_projects_refreshed,
        crate::commands::project_key_of,
        crate::commands::new_task_launch,
        crate::commands::new_task_skills,
        crate::commands::new_task_options,
        crate::commands::codex_desktop,
        crate::commands::codex_launch_status,
        crate::commands::cursor_launch_status,
        crate::commands::antigravity_launch_status,
        crate::commands::dsh_launch_status,
        crate::commands::codex_desktop_attachments,
        crate::commands::fork_task_init,
        crate::commands::fork_task_launch,
    ];
    handler(invoke)
}

#[inline(never)]
fn update(invoke: Invoke<Wry>) -> bool {
    let handler: fn(Invoke<Wry>) -> bool = tauri::generate_handler![
        crate::commands::get_app_version,
        crate::commands::update_check,
        crate::commands::update_get_notes,
        crate::commands::update_get_version_notes,
        crate::commands::update_apply,
        crate::commands::update_prepare,
        crate::commands::update_dismiss,
        crate::commands::restart_settings,
    ];
    handler(invoke)
}

#[cfg(test)]
mod tests {
    use super::{group_for, Group};

    #[test]
    fn routes_stack_heavy_commands_away_from_core() {
        assert_eq!(group_for("feishu_detect_prepare"), Group::Channel);
        assert_eq!(group_for("feishu_detect_wait"), Group::Channel);
        assert_eq!(group_for("todos_projects_enriched"), Group::Todo);
        assert_eq!(group_for("todos_all_pending"), Group::Todo);
        assert_eq!(group_for("todo_sync_status"), Group::Todo);
        assert_eq!(group_for("new_task_projects_refreshed"), Group::Task);
        assert_eq!(group_for("agent_task_workspaces"), Group::Integration);
        assert_eq!(group_for("cursor_desktop_status"), Group::Integration);
        assert_eq!(group_for("antigravity_desktop"), Group::Integration);
        assert_eq!(group_for("antigravity_launch_status"), Group::Task);
        assert_eq!(group_for("dsh_launch_status"), Group::Task);
    }

    #[test]
    fn routes_representative_commands_to_each_group() {
        assert_eq!(group_for("popup_init"), Group::Core);
        assert_eq!(group_for("channel_health"), Group::Channel);
        assert_eq!(group_for("console_transcript"), Group::History);
        assert_eq!(group_for("todos_add"), Group::Todo);
        assert_eq!(group_for("fork_task_launch"), Group::Task);
        assert_eq!(group_for("new_task_options"), Group::Task);
        assert_eq!(group_for("new_task_skills"), Group::Task);
        assert_eq!(group_for("update_apply"), Group::Update);
        assert_eq!(group_for("update_dismiss"), Group::Update);
    }

    #[test]
    fn routes_the_setup_wizard_commands_to_their_own_group() {
        for command in [
            "setup_status",
            "setup_agents_scan",
            "setup_env_check",
            "setup_apply_agents",
            "setup_channel_status",
            "setup_skip",
            "setup_finish",
            "setup_login_item_enable",
            "setup_probe_start",
            "setup_probe_cancel",
            "open_setup",
            "popup_setup_hint",
            "popup_setup_hint_dismiss",
        ] {
            assert_eq!(group_for(command), Group::Setup, "{command}");
        }
        // The Channel branch matches `*_test` / `*_detect_*`: wizard commands must not fall in it.
        assert_eq!(group_for("setup_channel_status"), Group::Setup);
        assert_eq!(group_for("open_settings"), Group::Core);
    }

    /// The handler of each group, in the order of this file's functions.
    const HANDLERS: [(&str, Group); 9] = [
        ("development", Group::Development),
        ("setup", Group::Setup),
        ("core", Group::Core),
        ("integration", Group::Integration),
        ("channel", Group::Channel),
        ("history", Group::History),
        ("todo", Group::Todo),
        ("task", Group::Task),
        ("update", Group::Update),
    ];

    /// This file without its test module, whose own text mentions the macro as well.
    fn production_source() -> &'static str {
        include_str!("invoke.rs")
            .split("#[cfg(test)]")
            .next()
            .expect("the file has a production part")
    }

    /// Every handler function with the command names its `generate_handler!` list registers.
    /// The list is a literal inside the macro, so the source is the only place to read it from;
    /// an entry that is not a plain `crate::path::command` fails the test instead of being skipped.
    fn registered_commands() -> Vec<(&'static str, Vec<&'static str>)> {
        const OPEN: &str = "tauri::generate_handler![";
        let mut handlers = Vec::new();
        let mut rest = production_source();
        while let Some(start) = rest.find(OPEN) {
            let name = rest[..start]
                .rsplit("fn ")
                .next()
                .and_then(|declaration| declaration.split('(').next())
                .expect("a handler list sits inside a function");
            let list = &rest[start + OPEN.len()..];
            let end = list.find("];").expect("the registration list is closed");
            let commands = list[..end]
                .split(',')
                .map(str::trim)
                .filter(|entry| !entry.is_empty())
                .map(|entry| {
                    let path = entry
                        .strip_prefix("crate::")
                        .unwrap_or_else(|| panic!("`{entry}` is not a `crate::` path"));
                    assert!(
                        path.chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':'),
                        "unexpected registration entry `{entry}`"
                    );
                    path.rsplit("::").next().expect("a path has a last segment")
                })
                .collect();
            handlers.push((name, commands));
            rest = &list[end..];
        }
        handlers
    }

    /// A command that is registered in one handler but routed to another one is rejected by the
    /// handler that receives it, as if it did not exist.
    #[test]
    fn every_registered_command_is_routed_to_the_handler_that_registers_it() {
        let handlers = registered_commands();
        assert_eq!(
            handlers.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
            HANDLERS.map(|(name, _)| name),
            "one handler per group, in the order of the groups"
        );
        let mut seen = std::collections::HashSet::new();
        for ((name, commands), (_, group)) in handlers.iter().zip(HANDLERS) {
            assert!(!commands.is_empty(), "`{name}` registers no command");
            for command in commands {
                assert!(seen.insert(*command), "`{command}` is registered twice");
                assert_eq!(
                    group_for(command),
                    group,
                    "`{command}` is registered in `{name}` but routed elsewhere"
                );
            }
        }
    }

    #[test]
    fn each_group_is_dispatched_to_its_own_handler() {
        for (name, group) in HANDLERS {
            let arm = format!("Group::{group:?} => {name}(invoke),");
            assert!(production_source().contains(&arm), "missing `{arm}`");
        }
    }
}
