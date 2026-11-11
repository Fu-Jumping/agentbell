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
    let test = MenuItem::with_id(app, "test", "发送测试提醒", true, None::<&str>)?;
    let show = MenuItem::with_id(app, "show", "显示最后一条", true, None::<&str>)?;
    let ack = MenuItem::with_id(app, "ack", "确认当前提醒", true, None::<&str>)?;
    let mute = MenuItem::with_id(app, "mute", "静音 / 取消静音", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出 AgentBell", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&test, &show, &ack, &mute, &quit])?;

    let tray_state = state.clone();
    let mut builder = TrayIconBuilder::new()
        .tooltip("AgentBell")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "quit" => app.exit(0),
            "test" => tray_state.emit_test(),
            "show" => tray_state.show_last(),
            "ack" => tray_state.ack_all("tray:ack"),
            "mute" => {
                tray_state.toggle_mute();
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
            click_state.show_last();
        }
    });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    builder.build(app)?;
    Ok(())
}

pub fn show_reminder(state: &AppState, reminder: &Reminder) {
    let Some(app) = state.app.get() else {
        return;
    };
    let Some(window) = app.get_webview_window("card") else {
        return;
    };

    let payload = serde_json::to_string(reminder).unwrap_or_else(|_| "null".into());
    let _ = window.eval(&format!(
        "window.agentbellShow && window.agentbellShow({payload});"
    ));

    position_and_show(&window);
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

/// Windows：Win32 精确控制「置顶显示但不抢焦点」。
#[cfg(windows)]
fn position_and_show(window: &WebviewWindow) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    };
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    };

    let Some(hwnd) = hwnd_of(window) else {
        return;
    };
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        let scale = if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 };

        let mut point = POINT::default();
        if windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point).is_err() {
            return;
        }
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return;
        }

        let width = (380.0 * scale) as i32;
        let height = (178.0 * scale) as i32;
        let margin = (16.0 * scale) as i32;
        let x = info.rcWork.right - width - margin;
        let y = info.rcWork.bottom - height - margin;

        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

/// macOS / Linux：用 Tauri 的窗口 API 定位到鼠标所在屏幕右下角。
/// 注意：此分支未在真机上验证，行为差异（是否抢焦点）见 docs/cross-platform-plan.md。
#[cfg(not(windows))]
fn position_and_show(window: &WebviewWindow) {
    use tauri::PhysicalPosition;

    let app = window.app_handle().clone();
    let Ok(cursor) = app.cursor_position() else {
        return;
    };
    let Ok(monitor) = app.monitor_from_point(cursor) else {
        return;
    };

    let scale = monitor.scale_factor();
    let width = (380.0 * scale) as i32;
    let height = (178.0 * scale) as i32;
    let margin = (16.0 * scale) as i32;
    let work = monitor.work_area();
    let x = work.x + work.width - width - margin;
    let y = work.y + work.height - height - margin;

    let _ = window.set_always_on_top(true);
    let _ = window.set_position(PhysicalPosition::new(x, y));
    let _ = window.set_size(tauri::PhysicalSize::new(width, height));
    let _ = window.show();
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
