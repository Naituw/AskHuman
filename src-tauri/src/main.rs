// HumanInLoop / AskHuman —— Rust + Tauri 跨平台实现入口。
//
// 注意：本程序既是 CLI（向 stdout 输出结果）又会按需弹出 GUI 窗口。
// 因此不设置 `windows_subsystem = "windows"`，以保证 Windows 上也能向终端写 stdout。
// （代价是 GUI 模式在 Windows 上可能伴随控制台窗口，后续单独处理。）

// The dead-code lint is enforced on macOS, which CI checks with clippy `-D warnings`. It stays off
// on Windows and Linux, where code reached only through another platform's cfg branches would be
// reported dead. An item that only Windows or Linux uses carries
// `#[cfg_attr(target_os = "macos", allow(dead_code))]` so macOS does not report it.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

mod agent_refs;
mod agents;
mod annotations;
mod antigravity_desktop;
mod app;
mod ask_question;
mod attachment_browser;
mod attachment_diff;
mod attachment_html;
mod attachment_markdown;
mod attachment_preview;
mod autochannel;
mod channels;
mod cli;
mod client;
mod codex_desktop;
mod commands;
mod config;
mod config_store;
mod confirm;
mod context_binding;
mod cursor_bg;
mod cursor_desktop;
mod daemon;
mod dev_instance;
mod dev_presets;
mod development;
mod dingtalk;
mod display;
mod dsh_host;
mod durable_sync;
mod executable;
mod export;
mod feishu;
mod file_lock;
mod gitutil;
#[cfg(target_os = "linux")]
mod gsettings_schema;
mod gui_host;
mod history;
mod hooks;
mod html_sandbox;
mod i18n;
mod idle;
mod image_bake;
mod image_resource;
mod image_thumbnail;
mod inline_links;
mod integrations;
mod ios;
mod ipc;
#[cfg(target_os = "linux")]
mod linux_runtime;
mod local_image;
mod local_time;
#[cfg(target_os = "macos")]
mod macos_attachment_preview;
#[cfg(target_os = "macos")]
mod macos_dock_icon;
#[cfg(target_os = "macos")]
mod macos_menu;
#[cfg(target_os = "macos")]
mod macos_quicklook;
#[cfg(target_os = "macos")]
mod macos_window_anim;
#[cfg(target_os = "macos")]
mod macos_window_order;
mod markdown_html;
mod mcp;
mod models;
mod msg_card;
mod onboarding;
mod path_identity;
mod paths;
mod perf;
mod permission_diff;
mod permission_memory;
mod permission_rules;
mod permission_shell;
mod permissions;
mod pi_host;
mod popup_drop;
mod preferences_sync;
mod preview_line;
mod project;
mod project_info;
mod prompts;
mod ref_markdown;
mod secrets;
mod select;
mod shell_safety;
mod show_last;
mod slack;
mod sound;
#[cfg(target_os = "macos")]
mod speech;
mod telegram;
mod textnorm;
mod todo_attachments;
mod todo_command;
mod todo_refs;
mod todo_sync;
mod todos;
mod uistate;
mod update;
mod watch;

fn main() {
    // Capture process birth ASAP so the `cli.start` perf milestone is accurate.
    perf::record_start();
    #[cfg(target_os = "linux")]
    executable::capture_launch_path();
    #[cfg(target_os = "linux")]
    linux_runtime::configure_gsettings();
    cli::dispatch();
}
