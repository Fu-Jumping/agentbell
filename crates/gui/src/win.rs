use crate::state::{AppState, Reminder};
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

// ---------------- 单实例 ----------------

#[cfg(windows)]
pub fn acquire_single_instance() -> bool {
    use std::time::Duration;
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;

    let name = HSTRING::from(agentbell_core::paths::instance_name());
    // 上一个实例收到 quit 后释放互斥量需要一点时间：短暂重试，避免重启抢跑。
    for _ in 0..10 {
        match unsafe { CreateMutexW(None, false, &name) } {
            Ok(handle) => {
                let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
                if !already {
                    // HANDLE 是裸句柄（Copy）：不关闭即持有，互斥量随进程存活。
                    let _ = handle;
                    return true;
                }
                std::thread::sleep(Duration::from_millis(300));
            }
            Err(_) => return true,
        }
    }
    false
}

/// Unix：锁文件实现；超过 24 小时的残留锁视为上次崩溃遗留，可以抢占。
#[cfg(unix)]
pub fn acquire_single_instance() -> bool {
    use std::io::Write;
    let path = agentbell_core::paths::lock_path();
    let _ = agentbell_core::paths::ensure_dirs();
    let try_lock = || {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|mut f| f.write_all(std::process::id().to_string().as_bytes()))
    };
    if try_lock().is_ok() {
        return true;
    }
    let stale = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| at.elapsed().ok())
        .map(|age| age.as_secs() > 24 * 3600)
        .unwrap_or(false);
    if stale {
        let _ = std::fs::remove_file(&path);
        return try_lock().is_ok();
    }
    false
}

// ---------------- 窗口与托盘 ----------------

pub fn create_card_window(app: &AppHandle) -> tauri::Result<()> {
    WebviewWindowBuilder::new(app, "card", WebviewUrl::App("index.html".into()))
        .title("AgentBell")
        .inner_size(380.0, 178.0)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        .visible(false)
        .resizable(false)
        .shadow(false)
        .build()?;
    Ok(())
}

pub fn create_tray(app: &AppHandle, state: Arc<AppState>) -> tauri::Result<()> {
    use tauri::menu::Submenu;

    let test = MenuItem::with_id(app, "test", "发送测试提醒", true, None::<&str>)?;
    let show = MenuItem::with_id(app, "show", "显示最后一条", true, None::<&str>)?;
    let list = MenuItem::with_id(app, "list", "待处理列表", true, None::<&str>)?;
    let unmute = MenuItem::with_id(app, "unmute", "取消静音", true, None::<&str>)?;
    let m30 = MenuItem::with_id(app, "mute30", "静音 30 分钟", true, None::<&str>)?;
    let m60 = MenuItem::with_id(app, "mute60", "静音 1 小时", true, None::<&str>)?;
    let m180 = MenuItem::with_id(app, "mute180", "静音 3 小时", true, None::<&str>)?;
    let mute_menu = Submenu::with_items(app, "静音", true, &[&m30, &m60, &m180, &unmute])?;
    let quit = MenuItem::with_id(app, "quit", "退出 AgentBell", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&test, &show, &list, &mute_menu, &quit])?;

    let tray_state = state.clone();
    let mut builder = TrayIconBuilder::new()
        .tooltip("AgentBell")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "quit" => app.exit(0),
            "test" => tray_state.emit_test(),
            "show" => tray_state.show_last(),
            "list" => tray_state.open_pending_list(),
            "mute30" => {
                tray_state.mute_for_minutes(30);
            }
            "mute60" => {
                tray_state.mute_for_minutes(60);
            }
            "mute180" => {
                tray_state.mute_for_minutes(180);
            }
            "unmute" => {
                tray_state.mute_for_minutes(0);
            }
            _ => {}
        });

    let click_state = state.clone();
    builder = builder.on_tray_icon_event(move |_tray, event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            // 多条待处理时左键直接看列表；否则显示最后一条卡片。
            if click_state.pending() >= 2 {
                click_state.open_pending_list();
            } else {
                click_state.show_last();
            }
        }
    });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    let tray = builder.build(app)?;
    let _ = state.tray.set(tray);
    Ok(())
}

pub fn show_reminder(state: &AppState, reminder: &Reminder) {
    let Some(app) = state.app.get() else {
        crate::pipe::log("show_reminder: no app handle");
        return;
    };
    let Some(window) = app.get_webview_window("card") else {
        crate::pipe::log("show_reminder: card window missing");
        return;
    };

    let payload = serde_json::to_string(reminder).unwrap_or_else(|_| "null".into());
    let _ = window.eval(&format!(
        "window.agentbellShow && window.agentbellShow({payload});"
    ));

    anchor_and_show(&window, 380.0, 178.0);
}

/// 打开待处理列表视图；没有待处理时收起窗口。
pub fn show_pending_list(state: &AppState) {
    let items = state.pending_items();
    let Some(app) = state.app.get() else {
        return;
    };
    let Some(window) = app.get_webview_window("card") else {
        return;
    };
    if items.is_empty() {
        hide_card(state);
        return;
    }
    let payload = serde_json::to_string(&items).unwrap_or_else(|_| "[]".into());
    let _ = window.eval(&format!(
        "window.agentbellShowList && window.agentbellShowList({payload});"
    ));
    // 列表高度由前端按内容量好后回调 resize_card 调整，这里只负责显示。
    let _ = window.show();
    let _ = window.set_always_on_top(true);
}

pub fn hide_card(state: &AppState) {
    let Some(app) = state.app.get() else {
        return;
    };
    let Some(window) = app.get_webview_window("card") else {
        return;
    };
    #[cfg(windows)]
    {
        if let Some(hwnd) = hwnd_of(&window) {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window.hide();
    }
}

#[cfg(windows)]
fn hwnd_of(window: &WebviewWindow) -> Option<windows::Win32::Foundation::HWND> {
    let raw = window.hwnd().ok()?;
    Some(windows::Win32::Foundation::HWND(raw.0 as *mut core::ffi::c_void))
}

// ---------------- 定位与显示 ----------------

/// 计算「本进程坐标空间 → 真实物理像素」下，把逻辑尺寸换算成应传给 SetWindowPos 的值。
/// 通过对比显示器信息的坐标宽度与真实物理像素宽度自动探测：
/// - 进程按物理坐标工作（per-monitor aware）：比例 = 显示器缩放比
/// - 进程坐标被虚拟化放大：比例 = 缩放比 × 虚拟化系数
/// 两种情况都能得到正确的 SetWindowPos 尺寸。
#[cfg(windows)]
unsafe fn win32_scale_for(hmon: windows::Win32::Graphics::Gdi::HMONITOR) -> f64 {
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::{
        EnumDisplaySettingsW, GetMonitorInfoW, DEVMODEW, ENUM_CURRENT_SETTINGS, MONITORINFO,
        MONITORINFOEXW,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if !GetMonitorInfoW(hmon, &mut info as *mut _ as *mut MONITORINFO).as_bool() {
        return 1.0;
    }
    let mut dm = DEVMODEW::default();
    dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
    let mut dpi: u32 = 0;
    let mut dpi_y: u32 = 0;
    let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
    let s = if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 };
    if EnumDisplaySettingsW(PCWSTR::from_raw(info.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm)
        .as_bool()
        && dm.dmPelsWidth > 0
    {
        let gui_w = (info.monitorInfo.rcMonitor.right - info.monitorInfo.rcMonitor.left) as f64;
        let phys_w = dm.dmPelsWidth as f64;
        if gui_w > 0.0 {
            return s * (gui_w / phys_w);
        }
    }
    s
}

/// Windows：Win32 精确控制「置顶显示但不抢焦点」，支持指定逻辑尺寸（单卡/列表）。
#[cfg(windows)]
fn anchor_and_show(window: &WebviewWindow, logical_w: f64, logical_h: f64) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    };

    let Some(hwnd) = hwnd_of(window) else {
        crate::pipe::log("anchor_and_show: no hwnd");
        return;
    };
    unsafe {
        let mut point = POINT::default();
        if windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point).is_err() {
            crate::pipe::log("anchor_and_show: GetCursorPos failed");
            return;
        }
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            crate::pipe::log("anchor_and_show: GetMonitorInfoW failed");
            return;
        }

        let scale = win32_scale_for(monitor);
        let width = (logical_w * scale) as i32;
        let height = (logical_h * scale) as i32;
        let margin = (16.0 * scale) as i32;
        let x = info.rcWork.right - width - margin;
        let y = info.rcWork.bottom - height - margin;

        let placed = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        if placed.is_err() {
            crate::pipe::log(&format!(
                "anchor_and_show: SetWindowPos failed at {x},{y} {width}x{height} err={:?}",
                placed.unwrap_err()
            ));
        } else {
            crate::pipe::log(&format!(
                "anchor_and_show: ok at {x},{y} {width}x{height} scale={scale:.2} cursor={}",
                point.x
            ));
        }
    }
}

/// macOS / Linux：用 Tauri 的窗口 API 定位到鼠标所在屏幕右下角。
/// 注意：此分支未在真机上验证，行为差异（是否抢焦点）见 docs/cross-platform-plan.md。
#[cfg(not(windows))]
fn anchor_and_show(window: &WebviewWindow, logical_w: f64, logical_h: f64) {
    use tauri::PhysicalPosition;

    let app = window.app_handle().clone();
    let Ok(cursor) = app.cursor_position() else {
        return;
    };
    let Ok(monitor) = app.monitor_from_point(cursor) else {
        return;
    };

    let scale = monitor.scale_factor();
    let width = (logical_w * scale) as i32;
    let height = (logical_h * scale) as i32;
    let margin = (16.0 * scale) as i32;
    let work = monitor.work_area();
    let x = work.x + work.width - width - margin;
    let y = work.y + work.height - height - margin;

    let _ = window.set_always_on_top(true);
    let _ = window.set_position(PhysicalPosition::new(x, y));
    let _ = window.set_size(tauri::PhysicalSize::new(width, height));
    let _ = window.show();
}

/// 前端量好内容高度后回调：调整窗口尺寸并保持右下角锚定。
#[tauri::command]
pub fn resize_card(state: tauri::State<'_, Arc<AppState>>, height: f64) {
    let Some(app) = state.app.get() else {
        return;
    };
    if let Some(window) = app.get_webview_window("card") {
        let h = height.clamp(120.0, 460.0);
        anchor_and_show(&window, 380.0, h);
    }
}

/// 列表行内撤销单条提醒。
#[tauri::command]
pub fn ack_one(state: tauri::State<'_, Arc<AppState>>, id: String) {
    state.dismiss(&id, "ui:ack_one");
}

/// 仅收起当前视图（不确认任何提醒）。
#[tauri::command]
pub fn dismiss_view(state: tauri::State<'_, Arc<AppState>>) {
    crate::pipe::log("dismiss_view");
    hide_card(state.inner().as_ref());
}

#[tauri::command]
pub fn ack(state: tauri::State<'_, Arc<AppState>>) {
    state.ack_all("ui:ack");
}

#[tauri::command]
pub fn dismiss(state: tauri::State<'_, Arc<AppState>>) {
    state.ack_all("ui:dismiss");
}

#[tauri::command]
pub fn open_project(state: tauri::State<'_, Arc<AppState>>) {
    let cwd = state
        .current
        .lock()
        .unwrap()
        .as_ref()
        .map(|r| r.cwd.clone())
        .unwrap_or_default();
    if !cwd.is_empty() {
        #[cfg(windows)]
        let _ = std::process::Command::new("explorer.exe").arg(cwd).spawn();
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("open").arg(cwd).spawn();
        #[cfg(all(unix, not(target_os = "macos")))]
        let _ = std::process::Command::new("xdg-open").arg(cwd).spawn();
    }
    state.ack_all("ui:open_project");
}

/// Win32 ShowWindow 的 SW_HIDE 常量（避免在文件顶部整体引入）。
#[cfg(windows)]
const SW_HIDE: windows::Win32::UI::WindowsAndMessaging::SHOW_WINDOW_CMD =
    windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
