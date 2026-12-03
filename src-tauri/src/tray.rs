use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    },
    time::{Duration, Instant},
};

use chrono::Local;
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    App, AppHandle, Emitter, Manager, Wry,
};

pub const TRAY_ID: &str = "offerflow-tray";

static QUITTING: AtomicBool = AtomicBool::new(false);
static SHUTDOWN_STARTED: AtomicBool = AtomicBool::new(false);
static TRAY_STATUS_ITEM: OnceLock<MenuItem<Wry>> = OnceLock::new();

pub fn is_quitting() -> bool {
    QUITTING.load(Ordering::SeqCst)
}

fn wait_for_browser_leases_drain(
    timeout: Duration,
    poll_interval: Duration,
    mut active_leases: impl FnMut() -> usize,
) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if active_leases() == 0 {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        std::thread::sleep(poll_interval.min(deadline - now));
    }
}

/// 应用真正退出（托盘退出、`Cmd+Q` 或未启用关闭到托盘时关闭窗口）的统一收尾。
/// 先通知全部任务停止，短暂等待浏览器租约归零，再关闭/强制回收托管 Chrome，防止孤儿进程。
pub fn prepare_app_exit() {
    QUITTING.store(true, Ordering::SeqCst);
    if SHUTDOWN_STARTED
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let _ = crate::task::JOB_TASK_MANAGER.stop_all();
    let drained = wait_for_browser_leases_drain(
        Duration::from_millis(1500),
        Duration::from_millis(100),
        crate::browser::active_browser_leases,
    );
    if drained {
        let _ = crate::browser::close_browser_session();
    }
    let _ = crate::browser::force_close_browser_session();
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

pub fn setup_tray(app: &App) -> tauri::Result<()> {
    let status_item = MenuItem::with_id(app, "tray_status", "OfferFlow · 空闲", false, None::<&str>)?;
    let _ = TRAY_STATUS_ITEM.set(status_item.clone());
    let sep1 = PredefinedMenuItem::separator(app)?;
    let open_item = MenuItem::with_id(app, "tray_open", "打开 OfferFlow", true, None::<&str>)?;
    let sync_boss_item =
        MenuItem::with_id(app, "tray_sync_boss", "同步 BOSS 沟通", true, None::<&str>)?;
    let sync_liepin_item =
        MenuItem::with_id(app, "tray_sync_liepin", "同步猎聘沟通", true, None::<&str>)?;
    let stop_all_item =
        MenuItem::with_id(app, "tray_stop_all", "停止全部任务", true, None::<&str>)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "tray_quit", "退出 OfferFlow", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &status_item,
            &sep1,
            &open_item,
            &sync_boss_item,
            &sync_liepin_item,
            &stop_all_item,
            &sep2,
            &quit_item,
        ],
    )?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip("OfferFlow · 空闲")
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "tray_open" => {
                show_main_window(app);
            }
            "tray_sync_boss" => {
                show_main_window(app);
                let _ = app.emit("tray-action", "sync_boss");
            }
            "tray_sync_liepin" => {
                show_main_window(app);
                let _ = app.emit("tray-action", "sync_liepin");
            }
            "tray_stop_all" => {
                let _ = crate::task::JOB_TASK_MANAGER.stop_all();
                refresh_tray_status(app);
            }
            "tray_quit" => {
                prepare_app_exit();
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }

    builder.build(app)?;
    Ok(())
}

fn should_hide_on_close_state(
    quitting: bool,
    has_active_tasks: bool,
    close_to_tray: Option<bool>,
) -> bool {
    if quitting {
        return false;
    }
    has_active_tasks || close_to_tray.unwrap_or(true)
}

#[cfg(test)]
fn should_hide_window_on_close_state(
    window_label: &str,
    quitting: bool,
    has_active_tasks: bool,
    close_to_tray: Option<bool>,
) -> bool {
    window_label == "main" && should_hide_on_close_state(quitting, has_active_tasks, close_to_tray)
}

/// 关闭主窗口时是否隐藏到系统托盘（退出中不拦截；任务运行中或开启 close_to_tray 时隐藏）。
pub fn should_hide_on_close(app_handle: &AppHandle) -> bool {
    let quitting = is_quitting();
    let overview = crate::task::JOB_TASK_MANAGER.overview();
    let has_active_tasks = overview.running_count > 0 || overview.queued_count > 0;
    let close_to_tray = crate::config::load_app_config_inner(app_handle.clone())
        .ok()
        .map(|cfg| cfg.close_to_tray);
    should_hide_on_close_state(quitting, has_active_tasks, close_to_tray)
}

fn format_tray_texts(
    running_count: usize,
    queued_count: usize,
    today_greets: u32,
    active_greet_platforms: usize,
    daily_limit: u32,
    unread_total: u32,
) -> (String, String) {
    // 每日上限按单平台生效；跨多平台投递时不把三平台总数除以单平台上限（避免出现 55/40）
    let (status_progress, title_progress) = if active_greet_platforms > 1 {
        (
            format!("今日已投 {today_greets} · {active_greet_platforms} 平台"),
            format!("已投 {today_greets}"),
        )
    } else if daily_limit > 0 {
        (
            format!("今日已投 {today_greets}/{daily_limit}"),
            format!("{today_greets}/{daily_limit}"),
        )
    } else {
        (
            format!("今日已投 {today_greets}"),
            format!("已投 {today_greets}"),
        )
    };

    let active = running_count > 0 || queued_count > 0;
    if active {
        let status_line = if unread_total > 0 {
            format!("运行中 · {status_progress} · {unread_total} 未读")
        } else {
            format!("运行中 · {status_progress}")
        };
        let macos_title = if unread_total > 0 {
            format!("{title_progress} · {unread_total} 未读")
        } else {
            title_progress
        };
        (status_line, macos_title)
    } else if unread_total > 0 {
        let status_line = format!("OfferFlow · 空闲 · {unread_total} 未读");
        let macos_title = if today_greets > 0 {
            format!("{title_progress} · {unread_total} 未读")
        } else {
            format!("{unread_total} 未读")
        };
        (status_line, macos_title)
    } else {
        let status_line = if today_greets > 0 {
            format!("OfferFlow · 空闲 · {status_progress}")
        } else {
            "OfferFlow · 空闲".to_string()
        };
        (status_line, String::new())
    }
}

/// 刷新系统托盘状态菜单、悬浮提示及 macOS 菜单栏摘要标题。
pub fn refresh_tray_status(app_handle: &AppHandle) {
    let overview = crate::task::JOB_TASK_MANAGER.overview();
    let jobs = crate::dao::job_detail_dao::try_list_shared();
    let today = Local::now().format("%Y-%m-%d").to_string();
    let boss_greets =
        crate::dao::job_detail_dao::count_jobs_on_date_for_platform(&jobs, "boss", &today);
    let liepin_greets =
        crate::dao::job_detail_dao::count_jobs_on_date_for_platform(&jobs, "liepin", &today);
    let job51_greets =
        crate::dao::job_detail_dao::count_jobs_on_date_for_platform(&jobs, "51job", &today);
    let today_greets = boss_greets
        .saturating_add(liepin_greets)
        .saturating_add(job51_greets);
    let active_greet_platforms = [boss_greets, liepin_greets, job51_greets]
        .into_iter()
        .filter(|&count| count > 0)
        .count();

    let daily_limit = crate::config::load_app_config_inner(app_handle.clone())
        .map(|cfg| cfg.periodic_delivery_config.max_greets_per_day)
        .unwrap_or(crate::config::DEFAULT_MAX_GREETS_PER_DAY);

    let unread_total: u32 = crate::dao::sync_state_dao::total_unread_count()
        .min(u32::MAX as usize) as u32;

    let (status_line, macos_title) = format_tray_texts(
        overview.running_count,
        overview.queued_count,
        today_greets,
        active_greet_platforms,
        daily_limit,
        unread_total,
    );

    if let Some(item) = TRAY_STATUS_ITEM.get() {
        let _ = item.set_text(&status_line);
    }

    if let Some(tray) = app_handle.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(&status_line));
        #[cfg(target_os = "macos")]
        {
            let _ = tray.set_title(Some(&macos_title));
        }
        #[cfg(not(target_os = "macos"))]
        let _ = macos_title;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_status_formatting_covers_idle_running_and_unread() {
        let (status, title) = format_tray_texts(0, 0, 0, 0, 40, 0);
        assert_eq!(status, "OfferFlow · 空闲");
        assert_eq!(title, "");

        let (status, title) = format_tray_texts(1, 0, 18, 1, 40, 2);
        assert_eq!(status, "运行中 · 今日已投 18/40 · 2 未读");
        assert_eq!(title, "18/40 · 2 未读");

        let (status, title) = format_tray_texts(1, 0, 5, 1, 40, 0);
        assert_eq!(status, "运行中 · 今日已投 5/40");
        assert_eq!(title, "5/40");

        let (status, title) = format_tray_texts(0, 0, 12, 1, 40, 3);
        assert_eq!(status, "OfferFlow · 空闲 · 3 未读");
        assert_eq!(title, "12/40 · 3 未读");

        let (status, title) = format_tray_texts(0, 0, 12, 1, 40, 0);
        assert_eq!(status, "OfferFlow · 空闲 · 今日已投 12/40");
        assert_eq!(title, "");
    }

    #[test]
    fn tray_status_does_not_divide_multi_platform_total_by_single_platform_limit() {
        let (status, title) = format_tray_texts(2, 0, 55, 2, 40, 0);
        assert_eq!(status, "运行中 · 今日已投 55 · 2 平台");
        assert_eq!(title, "已投 55");
        assert!(!status.contains("/40"));
        assert!(!title.contains("/40"));

        let (status, title) = format_tray_texts(1, 0, 75, 3, 40, 4);
        assert_eq!(status, "运行中 · 今日已投 75 · 3 平台 · 4 未读");
        assert_eq!(title, "已投 75 · 4 未读");

        let (status, title) = format_tray_texts(0, 0, 55, 2, 40, 0);
        assert_eq!(status, "OfferFlow · 空闲 · 今日已投 55 · 2 平台");
        assert_eq!(title, "");
    }

    #[test]
    fn wait_for_browser_leases_drain_exits_on_zero_and_respects_timeout() {
        // 初始即 0：立即返回 true
        let mut checks = 0usize;
        assert!(wait_for_browser_leases_drain(
            Duration::from_millis(200),
            Duration::from_millis(10),
            || {
                checks += 1;
                0
            },
        ));
        assert_eq!(checks, 1);

        // 轮询 3 次后归零：返回 true
        let mut remaining = 2usize;
        assert!(wait_for_browser_leases_drain(
            Duration::from_millis(200),
            Duration::from_millis(10),
            || {
                let current = remaining;
                remaining = remaining.saturating_sub(1);
                current
            },
        ));

        // 持续非零：超时后返回 false
        assert!(!wait_for_browser_leases_drain(
            Duration::from_millis(30),
            Duration::from_millis(10),
            || 1,
        ));
    }

    #[test]
    fn should_hide_on_close_state_respects_quitting_active_tasks_config_and_window_label() {
        // T1-CF02-01: not quitting + close_to_tray Some(true)/None or active tasks -> true
        assert!(should_hide_on_close_state(false, false, Some(true)));
        assert!(should_hide_on_close_state(false, false, None));
        assert!(should_hide_on_close_state(false, true, Some(false)));
        assert!(!should_hide_on_close_state(false, false, Some(false)));
        assert!(!should_hide_on_close_state(true, true, Some(true)));
        assert!(!should_hide_on_close_state(true, false, None));

        // T2-CF02-04: secondary windows (!= "main") never intercept close
        assert!(should_hide_window_on_close_state("main", false, false, Some(true)));
        assert!(!should_hide_window_on_close_state("settings", false, true, Some(true)));
        assert!(!should_hide_window_on_close_state("main", true, true, Some(true)));
    }

    #[test]
    fn tray_status_single_platform_running_with_unread_formats_exact_counts() {
        // T1-CF02-02: (1, 0, 12, 1, 40, 4) -> includes "12/40" and "4 未读" with `·`
        let (status, title) = format_tray_texts(1, 0, 12, 1, 40, 4);
        assert_eq!(status, "运行中 · 今日已投 12/40 · 4 未读");
        assert_eq!(title, "12/40 · 4 未读");
    }

    #[test]
    fn tray_unread_matches_canonical_sync_state_after_unmatched_chats_and_clear() {
        use crate::dao::sync_state_dao::{
            clear_unread_for_job_in, total_unread_count_from, PlatformSyncMeta, SyncStateFile,
            SyncedJobSignal,
        };

        let mut state = SyncStateFile::default();
        state.platforms.insert(
            "boss".into(),
            PlatformSyncMeta {
                platform: "boss".into(),
                last_unread_total: 3,
                ..Default::default()
            },
        );
        state.signals.insert(
            "boss:1".into(),
            SyncedJobSignal {
                job_id: "boss:1".into(),
                platform: "boss".into(),
                unread_count: 1,
                ..Default::default()
            },
        );

        let before = total_unread_count_from(&state) as u32;
        assert_eq!(before, 3);
        let (status_before, title_before) = format_tray_texts(0, 0, 0, 0, 40, before);
        assert_eq!(status_before, "OfferFlow · 空闲 · 3 未读");
        assert_eq!(title_before, "3 未读");

        assert!(clear_unread_for_job_in(&mut state, "boss:1"));
        let after = total_unread_count_from(&state) as u32;
        assert_eq!(after, 2);
        let (status_after, title_after) = format_tray_texts(0, 0, 0, 0, 40, after);
        assert_eq!(status_after, "OfferFlow · 空闲 · 2 未读");
        assert_eq!(title_after, "2 未读");
    }
}
