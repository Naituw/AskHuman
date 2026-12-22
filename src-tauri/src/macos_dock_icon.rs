//! 运行时设置 Dock / Cmd+Tab 图标。
//!
//! 裸二进制（非 .app 包）运行时不会读取 bundle 的 icon.icns，Dock 会显示通用图标。
//! 这里在 GUI 启动（主线程）时，把内嵌的 PNG 设为 `NSApplication.applicationIconImage`，
//! 覆盖当前进程的 Dock 图标（同时影响 Cmd+Tab 切换器）。
//!
//! 注意：仅影响「运行中的进程」，不改变 bundle 身份；macOS 不会自动加圆角，
//! 形状/留白完全取决于所给 PNG（见 icons/icon.png）。

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSImage, NSRequestUserAttentionType};
use objc2_foundation::{NSData, NSString};

/// 内嵌的图标位图。替换 `icons/icon.png`（建议 1024×1024、透明背景、已做 squircle 圆角+留白）即可换图。
const ICON_PNG: &[u8] = include_bytes!("../icons/icon.png");

/// Minimum time a process stays in `Regular` activation policy before demoting to `Accessory`.
///
/// Empirically on macOS, `Dock.app` runs an asynchronous ~450-500ms tile animation on
/// `Accessory -> Regular` (while `NSRunningApplication.activationPolicy` KVO fires in <1ms
/// for LaunchServices only). Demoting to `Accessory` and promoting back to `Regular` within
/// that window orphans the in-flight Dock tile permanently (surviving process exit as a generic
/// `exec` icon until `Dock` restarts). Holding `Regular` for 1s (>2x the observed boundary,
/// matching `tao`'s `DOCK_SHOW_TIMEOUT`) guarantees every pair of promotions is separated by
/// at least 1s while keeping `Regular` promotions instant.
const MIN_REGULAR_DWELL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Policy {
    Regular,
    Accessory,
    Prohibited,
}

impl From<tauri::ActivationPolicy> for Policy {
    fn from(value: tauri::ActivationPolicy) -> Self {
        match value {
            tauri::ActivationPolicy::Regular => Self::Regular,
            tauri::ActivationPolicy::Accessory => Self::Accessory,
            tauri::ActivationPolicy::Prohibited => Self::Prohibited,
            _ => Self::Regular,
        }
    }
}

impl From<Policy> for tauri::ActivationPolicy {
    fn from(value: Policy) -> Self {
        match value {
            Policy::Regular => Self::Regular,
            Policy::Accessory => Self::Accessory,
            Policy::Prohibited => Self::Prohibited,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Transition {
    Noop,
    ApplyNow { policy: Policy, refresh_icon: bool },
    DeferAccessory { delay: Duration, generation: u64 },
}

struct PolicyGuard {
    current: Policy,
    last_regular_at: Option<Instant>,
    generation: u64,
    pending_demote_gen: Option<u64>,
}

impl PolicyGuard {
    fn new() -> Self {
        Self {
            current: Policy::Regular,
            last_regular_at: None,
            generation: 0,
            pending_demote_gen: None,
        }
    }

    fn configure_initial(&mut self, policy: Policy, now: Instant) {
        self.current = policy;
        self.last_regular_at = (policy == Policy::Regular).then_some(now);
        self.generation = self.generation.wrapping_add(1);
        self.pending_demote_gen = None;
    }

    fn mark_app_ready(&mut self, now: Instant) -> bool {
        if self.current == Policy::Regular {
            self.last_regular_at = Some(now);
            true
        } else {
            false
        }
    }

    fn request(&mut self, target: Policy, now: Instant) -> Transition {
        match target {
            Policy::Regular => {
                // Cancel any pending demotion before checking whether the policy already matches.
                self.generation = self.generation.wrapping_add(1);
                self.pending_demote_gen = None;
                if self.current == Policy::Regular {
                    return Transition::Noop;
                }
                self.current = Policy::Regular;
                self.last_regular_at = Some(now);
                Transition::ApplyNow {
                    policy: Policy::Regular,
                    refresh_icon: true,
                }
            }
            Policy::Accessory => {
                if self.current == Policy::Accessory {
                    self.pending_demote_gen = None;
                    return Transition::Noop;
                }
                if self.current == Policy::Regular {
                    if let Some(entered) = self.last_regular_at {
                        let elapsed = now.saturating_duration_since(entered);
                        if elapsed < MIN_REGULAR_DWELL {
                            if self.pending_demote_gen == Some(self.generation) {
                                return Transition::Noop;
                            }
                            self.pending_demote_gen = Some(self.generation);
                            return Transition::DeferAccessory {
                                delay: MIN_REGULAR_DWELL - elapsed,
                                generation: self.generation,
                            };
                        }
                    }
                }
                self.current = Policy::Accessory;
                self.generation = self.generation.wrapping_add(1);
                self.pending_demote_gen = None;
                Transition::ApplyNow {
                    policy: Policy::Accessory,
                    refresh_icon: false,
                }
            }
            Policy::Prohibited => {
                self.generation = self.generation.wrapping_add(1);
                self.pending_demote_gen = None;
                if self.current == Policy::Prohibited {
                    return Transition::Noop;
                }
                self.current = Policy::Prohibited;
                Transition::ApplyNow {
                    policy: Policy::Prohibited,
                    refresh_icon: false,
                }
            }
        }
    }

    fn complete_deferred_accessory(&mut self, expected_gen: u64, now: Instant) -> Transition {
        if self.generation != expected_gen
            || self.pending_demote_gen != Some(expected_gen)
            || self.current != Policy::Regular
        {
            return Transition::Noop;
        }
        if let Some(entered) = self.last_regular_at {
            let elapsed = now.saturating_duration_since(entered);
            if elapsed < MIN_REGULAR_DWELL {
                return Transition::DeferAccessory {
                    delay: MIN_REGULAR_DWELL - elapsed,
                    generation: expected_gen,
                };
            }
        }
        self.current = Policy::Accessory;
        self.generation = self.generation.wrapping_add(1);
        self.pending_demote_gen = None;
        Transition::ApplyNow {
            policy: Policy::Accessory,
            refresh_icon: false,
        }
    }
}

fn policy_guard() -> &'static Mutex<PolicyGuard> {
    static GUARD: OnceLock<Mutex<PolicyGuard>> = OnceLock::new();
    GUARD.get_or_init(|| Mutex::new(PolicyGuard::new()))
}

/// Configure the initial macOS activation policy during Tauri `setup` (before
/// `applicationDidFinishLaunching:`) and keep the runtime guard in sync.
pub fn configure_initial_policy(app: &mut tauri::App, policy: tauri::ActivationPolicy) {
    let target = Policy::from(policy);
    app.set_activation_policy(target.into());
    policy_guard()
        .lock()
        .unwrap()
        .configure_initial(target, Instant::now());
    if target == Policy::Regular {
        set_dock_icon();
    }
}

/// Synchronize the guard timestamp and Dock icon once `applicationDidFinishLaunching:` has
/// applied `tao`'s initial activation policy (`RunEvent::Ready`).
pub fn on_app_ready() {
    let refresh_icon = policy_guard()
        .lock()
        .unwrap()
        .mark_app_ready(Instant::now());
    if refresh_icon {
        set_dock_icon();
    }
}

/// Apply a runtime macOS activation policy change on the main thread:
/// skips no-op calls, restores the embedded Dock icon on every transition to `Regular`,
/// and enforces `MIN_REGULAR_DWELL` before demoting `Regular -> Accessory`.
pub fn set_activation_policy(app: &tauri::AppHandle, policy: tauri::ActivationPolicy) {
    let target = Policy::from(policy);
    if MainThreadMarker::new().is_some() {
        let transition = policy_guard()
            .lock()
            .unwrap()
            .request(target, Instant::now());
        apply_transition(app, transition);
        return;
    }
    let app_for_main = app.clone();
    let _ = app.run_on_main_thread(move || {
        let transition = policy_guard()
            .lock()
            .unwrap()
            .request(target, Instant::now());
        apply_transition(&app_for_main, transition);
    });
}

fn apply_transition(app: &tauri::AppHandle, transition: Transition) {
    match transition {
        Transition::Noop => {}
        Transition::ApplyNow {
            policy,
            refresh_icon,
        } => {
            let _ = app.set_activation_policy(policy.into());
            if refresh_icon {
                set_dock_icon();
            }
        }
        Transition::DeferAccessory { delay, generation } => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(delay).await;
                let app_for_main = app.clone();
                let _ = app.run_on_main_thread(move || {
                    let next = policy_guard()
                        .lock()
                        .unwrap()
                        .complete_deferred_accessory(generation, Instant::now());
                    apply_transition(&app_for_main, next);
                });
            });
        }
    }
}

/// 把内嵌 PNG 设为当前进程的 Dock 图标。必须在主线程调用（Tauri `setup` 闭包即主线程）。
/// 任一步失败都静默返回，不影响弹窗主流程。
pub fn set_dock_icon() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    // Decode the embedded 1024x1024 PNG once on the main thread and reuse the NSImage across shows.
    thread_local! {
        static CACHED_ICON: std::cell::OnceCell<Option<Retained<NSImage>>> =
            const { std::cell::OnceCell::new() };
    }
    CACHED_ICON.with(|cell| {
        let image = cell.get_or_init(|| {
            let data = NSData::with_bytes(ICON_PNG);
            NSImage::initWithData(NSImage::alloc(), &data)
        });
        if let Some(image) = image {
            let app = NSApplication::sharedApplication(mtm);
            unsafe { app.setApplicationIconImage(Some(image)) };
        }
    });
}

pub fn bounce_once() {
    let mtm = MainThreadMarker::new().expect("Dock attention runs on the main thread");
    NSApplication::sharedApplication(mtm)
        .requestUserAttention(NSRequestUserAttentionType::InformationalRequest);
}

/// 弹窗出现时引起注意：Dock 图标跳动（通知式）+ 角标显示提问个数。
/// 仅 popup 模式调用。注意：App 已是活跃应用时系统不会跳动。
pub fn announce_questions(count: usize) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);

    // Dock 角标：显示待回答的提问个数。
    let badge = NSString::from_str(&count.to_string());
    app.dockTile().setBadgeLabel(Some(&badge));

    // 通知式跳动：CriticalRequest 会持续跳动直到 App 被激活。
    app.requestUserAttention(NSRequestUserAttentionType::CriticalRequest);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accessory_to_regular_refreshes_icon_and_skips_redundant_regular() {
        let t0 = Instant::now();
        let mut guard = PolicyGuard::new();
        guard.configure_initial(Policy::Accessory, t0);
        assert!(!guard.mark_app_ready(t0 + Duration::from_millis(10)));

        assert_eq!(
            guard.request(Policy::Regular, t0 + Duration::from_millis(20)),
            Transition::ApplyNow {
                policy: Policy::Regular,
                refresh_icon: true,
            }
        );
        assert_eq!(
            guard.request(Policy::Regular, t0 + Duration::from_millis(30)),
            Transition::Noop
        );
    }

    #[test]
    fn rapid_regular_to_accessory_defers_and_cancels_on_new_regular() {
        let t0 = Instant::now();
        let mut guard = PolicyGuard::new();
        guard.configure_initial(Policy::Accessory, t0);

        let t1 = t0 + Duration::from_millis(100);
        assert_eq!(
            guard.request(Policy::Regular, t1),
            Transition::ApplyNow {
                policy: Policy::Regular,
                refresh_icon: true,
            }
        );

        let t2 = t1 + Duration::from_millis(80);
        let gen = match guard.request(Policy::Accessory, t2) {
            Transition::DeferAccessory { delay, generation } => {
                assert_eq!(delay, Duration::from_millis(920));
                generation
            }
            other => panic!("expected DeferAccessory, got {other:?}"),
        };

        // Repeated Accessory requests while already deferred do not spawn extra timers.
        assert_eq!(
            guard.request(Policy::Accessory, t1 + Duration::from_millis(120)),
            Transition::Noop
        );

        // New Regular request cancels the pending demotion and keeps the app Regular.
        assert_eq!(
            guard.request(Policy::Regular, t1 + Duration::from_millis(150)),
            Transition::Noop
        );
        assert_eq!(
            guard.complete_deferred_accessory(gen, t1 + Duration::from_secs(2)),
            Transition::Noop
        );
    }

    #[test]
    fn deferred_accessory_applies_once_dwell_expires_and_redefers_early_wakeup() {
        let t0 = Instant::now();
        let mut guard = PolicyGuard::new();
        guard.configure_initial(Policy::Accessory, t0);

        let t_reg = t0 + Duration::from_millis(50);
        let _ = guard.request(Policy::Regular, t_reg);

        let gen = match guard.request(Policy::Accessory, t_reg + Duration::from_millis(100)) {
            Transition::DeferAccessory { delay, generation } => {
                assert_eq!(delay, Duration::from_millis(900));
                generation
            }
            other => panic!("expected DeferAccessory, got {other:?}"),
        };

        // Wakeup 5ms early re-defers for the remaining 5ms.
        assert_eq!(
            guard.complete_deferred_accessory(gen, t_reg + Duration::from_millis(995)),
            Transition::DeferAccessory {
                delay: Duration::from_millis(5),
                generation: gen,
            }
        );

        // Once full dwell elapsed, demotion executes and clears pending state.
        assert_eq!(
            guard.complete_deferred_accessory(gen, t_reg + Duration::from_secs(1)),
            Transition::ApplyNow {
                policy: Policy::Accessory,
                refresh_icon: false,
            }
        );
        assert_eq!(
            guard.request(Policy::Accessory, t_reg + Duration::from_millis(1100)),
            Transition::Noop
        );
    }

    #[test]
    fn long_regular_dwell_demotes_immediately_and_repromotion_starts_fresh_window() {
        let t0 = Instant::now();
        let mut guard = PolicyGuard::new();
        guard.configure_initial(Policy::Accessory, t0);

        let t1 = t0 + Duration::from_millis(100);
        let _ = guard.request(Policy::Regular, t1);

        // After 1s in Regular, demotion to Accessory happens with zero delay.
        let t2 = t1 + Duration::from_secs(1);
        assert_eq!(
            guard.request(Policy::Accessory, t2),
            Transition::ApplyNow {
                policy: Policy::Accessory,
                refresh_icon: false,
            }
        );

        // Immediate promotion 20ms later succeeds and resets the 1s dwell timer.
        let t3 = t2 + Duration::from_millis(20);
        assert_eq!(
            guard.request(Policy::Regular, t3),
            Transition::ApplyNow {
                policy: Policy::Regular,
                refresh_icon: true,
            }
        );
        assert!(matches!(
            guard.request(Policy::Accessory, t3 + Duration::from_millis(50)),
            Transition::DeferAccessory { delay, .. } if delay == Duration::from_millis(950)
        ));
    }

    #[test]
    fn rapid_four_cycle_burst_keeps_single_regular_promotion() {
        let t0 = Instant::now();
        let mut guard = PolicyGuard::new();
        guard.configure_initial(Policy::Accessory, t0);

        let mut now = t0 + Duration::from_millis(150);
        let mut reg_applies = 0;
        let mut acc_applies = 0;
        let mut last_gen = None;

        for _ in 0..4 {
            if matches!(
                guard.request(Policy::Regular, now),
                Transition::ApplyNow {
                    policy: Policy::Regular,
                    refresh_icon: true,
                }
            ) {
                reg_applies += 1;
            }
            now += Duration::from_millis(80);
            match guard.request(Policy::Accessory, now) {
                Transition::ApplyNow {
                    policy: Policy::Accessory,
                    ..
                } => acc_applies += 1,
                Transition::DeferAccessory { generation, .. } => last_gen = Some(generation),
                Transition::Noop => {}
                other => panic!("unexpected transition: {other:?}"),
            }
            now += Duration::from_millis(20);
        }

        assert_eq!(reg_applies, 1);
        assert_eq!(acc_applies, 0);
        let gen = last_gen.expect("final Accessory request should be deferred");
        assert_eq!(
            guard.complete_deferred_accessory(gen, t0 + Duration::from_millis(1150)),
            Transition::ApplyNow {
                policy: Policy::Accessory,
                refresh_icon: false,
            }
        );
    }

    #[test]
    fn initial_regular_refreshes_icon_and_stamps_dwell_on_ready() {
        let t0 = Instant::now();
        let mut guard = PolicyGuard::new();
        guard.configure_initial(Policy::Regular, t0);
        let t_ready = t0 + Duration::from_millis(300);
        assert!(guard.mark_app_ready(t_ready));

        // Demoting 200ms after Ready defers for 800ms measured from Ready.
        assert!(matches!(
            guard.request(Policy::Accessory, t_ready + Duration::from_millis(200)),
            Transition::DeferAccessory { delay, .. } if delay == Duration::from_millis(800)
        ));
    }

    #[test]
    fn all_activation_policy_calls_route_through_macos_dock_icon() {
        let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut violations = Vec::new();
        let mut stack = vec![src_dir];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().and_then(|s| s.to_str()) != Some("rs") {
                    continue;
                }
                if path.file_name().and_then(|s| s.to_str()) == Some("macos_dock_icon.rs") {
                    continue;
                }
                let content = std::fs::read_to_string(&path).unwrap();
                for (idx, line) in content.lines().enumerate() {
                    let trimmed = line.trim_start();
                    if trimmed.starts_with("//") {
                        continue;
                    }
                    if line.contains(".set_activation_policy(") {
                        violations.push(format!("{}:{}: {}", path.display(), idx + 1, trimmed));
                    }
                }
            }
        }
        assert!(
            violations.is_empty(),
            "Direct `.set_activation_policy(` calls must go through `crate::macos_dock_icon`:\n{}",
            violations.join("\n")
        );
    }
}
