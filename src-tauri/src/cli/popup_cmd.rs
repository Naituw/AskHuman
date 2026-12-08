//! `AskHuman popup <reload|status>` subcommand for explicit Popup Host lifecycle control.

use crate::i18n::Lang;
use std::process::exit;

pub fn dispatch(args: &[String], lang: Lang) -> ! {
    let Some(sub) = args.first().map(String::as_str) else {
        print_help(lang);
        exit(0);
    };
    match sub {
        "reload" => cmd_reload(&args[1..], lang),
        "status" => cmd_status(&args[1..], lang),
        "help" | "-h" | "--help" => {
            print_help(lang);
            exit(0);
        }
        other => {
            eprintln!("AskHuman popup: unknown subcommand '{other}'");
            print_help(lang);
            exit(1);
        }
    }
}

fn print_help(lang: Lang) {
    match lang {
        Lang::Zh => println!(
            "用法:\n  AskHuman popup reload [--force]   无损重新加载当前弹窗进程并保留未提交草稿（旧版弹窗需 --force）\n  AskHuman popup status             查看当前弹窗进程是否已过时及是否支持无损换新"
        ),
        Lang::En => println!(
            "Usage:\n  AskHuman popup reload [--force]   Reload the Popup Host while preserving unsent drafts (--force skips draft handoff for older hosts)\n  AskHuman popup status             Show whether the active Popup Host is outdated and reloadable"
        ),
    }
}

fn cmd_reload(args: &[String], lang: Lang) -> ! {
    let mut force = false;
    for arg in args {
        match arg.as_str() {
            "--force" => force = true,
            "-h" | "--help" => {
                print_help(lang);
                exit(0);
            }
            other => {
                eprintln!("AskHuman popup reload: unknown option '{other}'");
                exit(1);
            }
        }
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    match rt.block_on(crate::client::reload_popup_host(force)) {
        Ok(outcome) => match outcome.status.as_str() {
            "reloaded" => {
                match lang {
                    Lang::Zh => {
                        if outcome.pending_count == 0 {
                            println!("已重新加载弹窗进程。");
                        } else if force {
                            println!(
                                "已强制重新加载弹窗进程（重放 {} 个待处理请求）。",
                                outcome.pending_count
                            );
                        } else {
                            println!(
                                "已无损重新加载弹窗进程（已保留 {} 个待处理请求及草稿）。",
                                outcome.pending_count
                            );
                        }
                    }
                    Lang::En => {
                        if outcome.pending_count == 0 {
                            println!("Popup host reloaded.");
                        } else if force {
                            println!(
                                "Popup host force-reloaded ({} pending request(s) replayed).",
                                outcome.pending_count
                            );
                        } else {
                            println!(
                                "Popup host reloaded ({} pending request(s) and drafts preserved).",
                                outcome.pending_count
                            );
                        }
                    }
                }
                exit(0);
            }
            "noHost" => {
                match lang {
                    Lang::Zh => println!("当前没有运行中的弹窗进程。"),
                    Lang::En => println!("No popup host is currently running."),
                }
                exit(0);
            }
            _ => {
                let detail = outcome.message.unwrap_or(outcome.status);
                eprintln!("AskHuman popup reload: {detail}");
                exit(1);
            }
        },
        Err(error) => {
            eprintln!("AskHuman popup reload: {error}");
            exit(1);
        }
    }
}

fn cmd_status(args: &[String], lang: Lang) -> ! {
    if args.iter().any(|a| matches!(a.as_str(), "-h" | "--help")) {
        print_help(lang);
        exit(0);
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    match rt.block_on(crate::client::request_status_result()) {
        Ok(Some(status)) => {
            match lang {
                Lang::Zh => {
                    println!(
                        "popup host: adopted={} reloadable={} active_requests={}",
                        status.popup_host_adopted,
                        status.popup_host_reloadable,
                        status.active_requests
                    );
                }
                Lang::En => {
                    println!(
                        "popup host: adopted={} reloadable={} active_requests={}",
                        status.popup_host_adopted,
                        status.popup_host_reloadable,
                        status.active_requests
                    );
                }
            }
            exit(0);
        }
        Ok(None) => {
            eprintln!("AskHuman popup status: daemon is not running");
            exit(1);
        }
        Err(error) => {
            eprintln!("AskHuman popup status: {error}");
            exit(1);
        }
    }
}
