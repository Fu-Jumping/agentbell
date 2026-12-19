use crate::state::{AppState, EventOrigin};
use agentbell_core::i18n::{t, Key};
use agentbell_core::ipc::MAX_IPC_BYTES;
use agentbell_core::paths;
use serde_json::{json, Value};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Semaphore;

const MAX_PIPE_CONNECTIONS: usize = 32;
#[cfg(not(test))]
const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
const MAX_LOG_LINE_CHARS: usize = 2048;
static LOG_LOCK: OnceLock<std::sync::Mutex<()>> = OnceLock::new();

pub fn spawn(state: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        server_loop(state).await;
    });
}

#[cfg(windows)]
fn current_user_pipe_sddl() -> Option<String> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
    use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    #[link(name = "advapi32")]
    extern "system" {
        fn ConvertSidToStringSidW(sid: *mut core::ffi::c_void, string_sid: *mut PWSTR) -> i32;
    }

    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return None;
        }
        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        if needed == 0 {
            let _ = CloseHandle(token);
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            needed,
            &mut needed,
        );
        let _ = CloseHandle(token);
        if ok.is_err() {
            return None;
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid_str = PWSTR::null();
        if ConvertSidToStringSidW(user.User.Sid.0, &mut sid_str) == 0 {
            return None;
        }
        let sid_text = sid_str.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(sid_str.0 as *mut core::ffi::c_void)));
        sid_text.map(|sid| format!("D:P(A;;GA;;;{sid})"))
    }
}

#[cfg(windows)]
fn create_pipe_instance(
    name: &str,
    first: bool,
    sddl: Option<&str>,
) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};

    const SDDL_REVISION_1: u32 = 1;

    #[link(name = "advapi32")]
    extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string_sd: PCWSTR,
            string_sd_revision: u32,
            sd: *mut PSECURITY_DESCRIPTOR,
            sd_size: *mut u32,
        ) -> i32;
    }

    let mut opts = tokio::net::windows::named_pipe::ServerOptions::new();
    opts.first_pipe_instance(first).reject_remote_clients(true);

    let Some(sddl) = sddl else {
        return opts.create(name);
    };

    let sddl_w: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: sddl_w 以 NUL 结尾；成功返回后在本次同步调用末尾通过 LocalFree 释放。
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl_w.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return opts.create(name);
    }
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };
    let res = unsafe {
        opts.create_with_security_attributes_raw(
            name,
            (&sa as *const SECURITY_ATTRIBUTES) as *mut core::ffi::c_void,
        )
    };
    unsafe {
        let _ = LocalFree(Some(HLOCAL(sd.0)));
    }
    res
}

#[cfg(windows)]
async fn server_loop(state: Arc<AppState>) {
    let name = paths::pipe_name();
    let limiter = Arc::new(Semaphore::new(MAX_PIPE_CONNECTIONS));
    let sddl: Option<String> = current_user_pipe_sddl();
    if sddl.is_none() {
        log("pipe security descriptor unavailable; falling back to default DACL");
    }
    let mut server: Option<tokio::net::windows::named_pipe::NamedPipeServer> = Some(loop {
        match create_pipe_instance(&name, true, sddl.as_deref()) {
            Ok(s) => break s,
            Err(err) => {
                log(&format!("pipe create failed: {err}"));
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    });
    loop {
        let current = match server.take() {
            Some(s) => s,
            None => match create_pipe_instance(&name, false, sddl.as_deref()) {
                Ok(s) => s,
                Err(err) => {
                    log(&format!("pipe recreate failed: {err}"));
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                }
            },
        };
        let connected = current.connect().await;
        // 立刻创建下一个实例接替监听，消除连接切换瞬间的管道空窗；
        // 若重建失败，留空等下一轮重建，绝不复用已连接句柄再次 connect。
        match create_pipe_instance(&name, false, sddl.as_deref()) {
            Ok(next) => server = Some(next),
            Err(err) => log(&format!("pipe recreate failed: {err}")),
        }
        if connected.is_err() {
            continue;
        }
        let Ok(permit) = limiter.clone().try_acquire_owned() else {
            log("pipe connection limit reached; dropping connection");
            continue;
        };
        let state = state.clone();
        tauri::async_runtime::spawn(async move {
            let _permit = permit;
            let mut reader = BufReader::new(current);
            serve_connection(&state, &mut reader).await;
        });
    }
}

/// 优雅退出时清理通信端点（Unix 下移除残留 socket 文件，Windows 命名管道由系统回收）。
pub fn cleanup_endpoint() {
    #[cfg(unix)]
    {
        let _ = std::fs::remove_file(paths::socket_path());
    }
}

#[cfg(unix)]
async fn server_loop(state: Arc<AppState>) {
    use std::os::unix::fs::PermissionsExt;
    let path = paths::socket_path();
    let _ = paths::ensure_dirs();
    let limiter = Arc::new(Semaphore::new(MAX_PIPE_CONNECTIONS));
    // 上一实例崩溃可能残留 socket 文件；连接失败则清掉重建。
    if path.exists() && tokio::net::UnixStream::connect(&path).await.is_err() {
        let _ = std::fs::remove_file(&path);
    }
    let listener = match tokio::net::UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(err) => {
            log(&format!("socket bind failed: {err}"));
            return;
        }
    };
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let Ok(permit) = limiter.clone().try_acquire_owned() else {
                    log("socket connection limit reached; dropping connection");
                    continue;
                };
                let state = state.clone();
                tauri::async_runtime::spawn(async move {
                    let _permit = permit;
                    let mut reader = BufReader::new(stream);
                    serve_connection(&state, &mut reader).await;
                });
            }
            Err(err) => {
                log(&format!("socket accept failed: {err}"));
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
}

/// 一问一答：有上限地读一行请求，在阻塞线程池中处理同步 IO/窗口操作，再回一行响应。
/// quit 指令在响应 flush 之后才退出进程，确保命令行端收到 ok: true。
async fn serve_connection(
    state: &Arc<AppState>,
    reader: &mut BufReader<impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>,
) {
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        let mut line = String::new();
        let n = (&mut *reader)
            .take((MAX_IPC_BYTES + 1) as u64)
            .read_line(&mut line)
            .await;
        let Ok(bytes_read) = n else {
            return;
        };
        if bytes_read == 0 {
            return;
        }
        if line.len() > MAX_IPC_BYTES {
            let err_resp = json!({"v": 1, "ok": false, "error": "request too large"}).to_string();
            let _ = reader.write_all(format!("{err_resp}\n").as_bytes()).await;
            let _ = reader.flush().await;
            return;
        }
        let trimmed = line.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let state_clone = state.clone();
        let (response, should_quit) = match tokio::task::spawn_blocking(move || {
            handle_line_with_quit(&state_clone, &trimmed)
        })
        .await
        {
            Ok(pair) => pair,
            Err(_) => (
                json!({"v": 1, "ok": false, "error": "internal error"}).to_string(),
                false,
            ),
        };
        let _ = reader.write_all(format!("{response}\n").as_bytes()).await;
        let _ = reader.flush().await;
        if should_quit {
            if let Some(app) = state.app.get() {
                app.exit(0);
            }
        }
    })
    .await;
}

#[cfg(test)]
fn handle_line(state: &AppState, line: &str) -> String {
    handle_line_with_quit(state, line).0
}

fn parse_optional_u64(
    payload: &Value,
    key: &str,
    err: &'static str,
) -> Result<Option<u64>, &'static str> {
    match payload.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().map(Some).ok_or(err),
    }
}

fn parse_optional_bool(
    payload: &Value,
    key: &str,
    err: &'static str,
) -> Result<Option<bool>, &'static str> {
    match payload.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_bool().map(Some).ok_or(err),
    }
}

fn parse_optional_str<'a>(
    payload: &'a Value,
    key: &str,
    err: &'static str,
) -> Result<Option<&'a str>, &'static str> {
    match payload.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_str().map(Some).ok_or(err),
    }
}

fn handle_line_with_quit(state: &AppState, line: &str) -> (String, bool) {
    let payload: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(err) => {
            return (
                json!({"v": 1, "ok": false, "error": format!("bad json: {err}")}).to_string(),
                false,
            );
        }
    };

    let kind = payload.get("kind").and_then(|v| v.as_str()).unwrap_or("");
    let id = payload.get("id").and_then(|v| v.as_str()).unwrap_or("");

    match kind {
        "event" => (
            state.handle_event(payload, EventOrigin::Live).to_string(),
            false,
        ),
        "command" => {
            let action = payload.get("action").and_then(|v| v.as_str()).unwrap_or("");
            match action {
                "status" => (
                    json!({
                        "v": 1,
                        "id": id,
                        "ok": true,
                        "version": agentbell_core::VERSION,
                        "pending": state.pending(),
                        "pending_items": state.pending_summaries(),
                        "muted": state.is_muted(),
                        "mute_remaining_secs": state.mute_remaining_secs(),
                        "paused": state.paused_active(),
                        "meeting": state.meeting_active(),
                        "meeting_remaining_secs": state.meeting_remaining_secs(),
                        "dnd_active": state.dnd_active(),
                        "dnd_remaining_secs": state.dnd_remaining_secs(),
                        "quiet_active": state.quiet_active(),
                        "quiet_remaining_secs": state.quiet_remaining_secs(),
                        "snoozed": state.snoozed_count(),
                        "snoozed_items": state.snoozed_summaries(),
                        "current": state.current_summary(),
                    })
                    .to_string(),
                    false,
                ),
                "ack" | "dismiss" => {
                    state.ack_all(&format!("pipe:{action}"));
                    (json!({"v": 1, "id": id, "ok": true}).to_string(), false)
                }
                "ack_one" => {
                    let target = payload
                        .get("target_id")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .unwrap_or("");
                    if target.is_empty() {
                        (
                            json!({"v": 1, "id": id, "ok": false, "error": "missing target_id"})
                                .to_string(),
                            false,
                        )
                    } else {
                        let found = state.dismiss(target, "pipe:ack_one");
                        (
                            json!({
                                "v": 1,
                                "id": id,
                                "ok": true,
                                "found": found,
                                "pending": state.pending(),
                            })
                            .to_string(),
                            false,
                        )
                    }
                }
                "list" => {
                    state.open_pending_list();
                    (
                        json!({"v": 1, "id": id, "ok": true, "count": state.pending()}).to_string(),
                        false,
                    )
                }
                "open" => {
                    let lang = state.effective_language();
                    let view = match parse_optional_str(&payload, "view", "invalid view") {
                        Ok(v) => v,
                        Err(err) => {
                            return (
                                json!({"v": 1, "id": id, "ok": false, "error": err}).to_string(),
                                false,
                            );
                        }
                    };
                    let tab = match parse_optional_str(&payload, "tab", "invalid tab") {
                        Ok(v) => v,
                        Err(err) => {
                            return (
                                json!({"v": 1, "id": id, "ok": false, "error": err}).to_string(),
                                false,
                            );
                        }
                    };
                    if let Err(err) = crate::win::check_open_args_lang(view, tab, lang) {
                        (
                            json!({"v": 1, "id": id, "ok": false, "error": err}).to_string(),
                            false,
                        )
                    } else if let Some(app) = state.app.get() {
                        crate::win::open_main(app, view, tab);
                        (json!({"v": 1, "id": id, "ok": true}).to_string(), false)
                    } else {
                        (
                            json!({"v": 1, "id": id, "ok": false, "error": t(Key::PipeUiNotReady, lang)})
                                .to_string(),
                            false,
                        )
                    }
                }
                "mute" => {
                    let minutes = match parse_optional_u64(&payload, "minutes", "invalid minutes") {
                        Ok(v) => v,
                        Err(err) => {
                            return (
                                json!({"v": 1, "id": id, "ok": false, "error": err}).to_string(),
                                false,
                            );
                        }
                    };
                    let remaining = match minutes {
                        Some(m) => state.mute_for_minutes(m),
                        None => {
                            state.toggle_mute();
                            state.mute_remaining_secs().unwrap_or(0)
                        }
                    };
                    (
                        json!({"v": 1, "id": id, "ok": true, "mute_remaining_secs": remaining})
                            .to_string(),
                        false,
                    )
                }
                "unmute" => {
                    state.mute_for_minutes(0);
                    (
                        json!({"v": 1, "id": id, "ok": true, "muted": false}).to_string(),
                        false,
                    )
                }
                "pause" => {
                    let paused_arg = match parse_optional_bool(&payload, "paused", "invalid paused")
                    {
                        Ok(v) => v,
                        Err(err) => {
                            return (
                                json!({"v": 1, "id": id, "ok": false, "error": err}).to_string(),
                                false,
                            );
                        }
                    };
                    let paused = match paused_arg {
                        Some(on) => state.set_paused(on),
                        None => state.toggle_pause(),
                    };
                    (
                        json!({"v": 1, "id": id, "ok": true, "paused": paused}).to_string(),
                        false,
                    )
                }
                "meeting" => {
                    let minutes = match parse_optional_u64(&payload, "minutes", "invalid minutes") {
                        Ok(v) => v,
                        Err(err) => {
                            return (
                                json!({"v": 1, "id": id, "ok": false, "error": err}).to_string(),
                                false,
                            );
                        }
                    };
                    match minutes {
                        Some(0) => state.cancel_meeting_mode(),
                        _ => state.start_meeting_mode(minutes.unwrap_or(60)),
                    }
                    (
                        json!({
                            "v": 1,
                            "id": id,
                            "ok": true,
                            "meeting": state.meeting_active(),
                            "meeting_remaining_secs": state.meeting_remaining_secs(),
                        })
                        .to_string(),
                        false,
                    )
                }
                "snooze" => {
                    let target =
                        match parse_optional_str(&payload, "target_id", "invalid target_id") {
                            Ok(v) => v.map(str::trim).filter(|s| !s.is_empty()),
                            Err(err) => {
                                return (
                                    json!({"v": 1, "id": id, "ok": false, "error": err})
                                        .to_string(),
                                    false,
                                );
                            }
                        };
                    let minutes_arg =
                        match parse_optional_u64(&payload, "minutes", "invalid minutes") {
                            Ok(v) => v,
                            Err(err) => {
                                return (
                                    json!({"v": 1, "id": id, "ok": false, "error": err})
                                        .to_string(),
                                    false,
                                );
                            }
                        };
                    if let Some(m) = minutes_arg {
                        if m == 0 || m > 1440 {
                            return (
                                json!({"v": 1, "id": id, "ok": false, "error": "invalid minutes"})
                                    .to_string(),
                                false,
                            );
                        }
                    }
                    let minutes = minutes_arg.unwrap_or(5);
                    match state.snooze_reminder_for(target, minutes, crate::state::UiSource::Card) {
                        Some((snoozed_id, mins, wake_at)) => (
                            json!({
                                "v": 1,
                                "id": id,
                                "ok": true,
                                "snoozed_id": snoozed_id,
                                "minutes": mins,
                                "wake_at": wake_at,
                                "snoozed": state.snoozed_count(),
                                "pending": state.pending(),
                            })
                            .to_string(),
                            false,
                        ),
                        None => (
                            json!({
                                "v": 1,
                                "id": id,
                                "ok": false,
                                "error": "no matching reminder to snooze",
                            })
                            .to_string(),
                            false,
                        ),
                    }
                }
                "wake" => {
                    let target =
                        match parse_optional_str(&payload, "target_id", "invalid target_id") {
                            Ok(v) => v.map(str::trim).filter(|s| !s.is_empty()),
                            Err(err) => {
                                return (
                                    json!({"v": 1, "id": id, "ok": false, "error": err})
                                        .to_string(),
                                    false,
                                );
                            }
                        };
                    let woken = state.wake_snoozed_by_id(target, crate::state::UiSource::Card);
                    if woken.is_empty() {
                        (
                            json!({
                                "v": 1,
                                "id": id,
                                "ok": false,
                                "error": "no matching snoozed reminder",
                                "snoozed": state.snoozed_count(),
                                "pending": state.pending(),
                            })
                            .to_string(),
                            false,
                        )
                    } else {
                        (
                            json!({
                                "v": 1,
                                "id": id,
                                "ok": true,
                                "woken": woken.len(),
                                "woken_ids": woken,
                                "snoozed": state.snoozed_count(),
                                "pending": state.pending(),
                            })
                            .to_string(),
                            false,
                        )
                    }
                }
                "test" => {
                    state.emit_test();
                    (json!({"v": 1, "id": id, "ok": true}).to_string(), false)
                }
                "show" => {
                    state.show_last();
                    (json!({"v": 1, "id": id, "ok": true}).to_string(), false)
                }
                "quit" => {
                    log("command quit");
                    (json!({"v": 1, "id": id, "ok": true}).to_string(), true)
                }
                _ => (
                    json!({"v": 1, "id": id, "ok": false, "error": "unknown action"}).to_string(),
                    false,
                ),
            }
        }
        _ => (
            json!({"v": 1, "ok": false, "error": "unknown kind"}).to_string(),
            false,
        ),
    }
}

fn sanitize_log_message(message: &str) -> String {
    let cleaned: String = message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    agentbell_core::util::truncate(cleaned.trim(), MAX_LOG_LINE_CHARS)
}

fn append_log_line_to(path: &std::path::Path, max_bytes: u64, message: &str) {
    let _guard = LOG_LOCK
        .get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let sanitized = sanitize_log_message(message);
    let line = format!(
        "{} {sanitized}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
    );
    // 日志超过上限时轮转成 <name>.1，防止长期运行无限膨胀；跳过符号链接与非普通文件。
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if !meta.file_type().is_file() {
            return;
        }
        if meta.len() > max_bytes {
            let mut bak_os = path.as_os_str().to_os_string();
            bak_os.push(".1");
            let backup = std::path::PathBuf::from(bak_os);
            let _ = std::fs::remove_file(&backup);
            let _ = std::fs::rename(path, &backup);
        }
    }
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(line.as_bytes());
    }
}

#[cfg(not(test))]
pub fn log(message: &str) {
    static DIRS_READY: OnceLock<()> = OnceLock::new();
    DIRS_READY.get_or_init(|| {
        let _ = paths::ensure_dirs();
    });
    let path = paths::logs_dir().join("gui.log");
    append_log_line_to(&path, MAX_LOG_BYTES, message);
}

#[cfg(test)]
pub fn log(_message: &str) {}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;
    use crate::state::AppState;

    /// 指令通道 open 的参数解析（内存状态，不碰真实数据）：名单内的视图与
    /// 页签放行；空串/缺省视为「不指定」放行；名单外的值回错误，命令行那头
    /// 能看到哪里写错了。后台界面句柄未就绪时同样回错误，不假装成功。
    #[test]
    fn open_action_parses_and_reports() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let state = AppState::new(tx);
        let mut s = crate::settings::Settings::default();
        s.ui_language = crate::settings::UiLanguage::ZhCn;
        *state.settings.lock().unwrap() = s;

        // 名单内的组合：参数合法，但测试环境没有界面句柄，如实回「未就绪」。
        let ok_view = handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"o1","action":"open","view":"list","tab":"history"}"#,
        );
        let parsed: Value = serde_json::from_str(&ok_view).unwrap();
        assert_eq!(parsed["ok"], false);
        assert!(
            parsed["error"].as_str().unwrap().contains("就绪"),
            "合法参数但无句柄，回未就绪：{parsed}"
        );

        // 名单外的视图：直接回错误并指出名单。
        let bad_view = handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"o2","action":"open","view":"home"}"#,
        );
        let parsed: Value = serde_json::from_str(&bad_view).unwrap();
        assert_eq!(parsed["ok"], false);
        assert!(
            parsed["error"].as_str().unwrap().contains("视图"),
            "{parsed}"
        );

        // 名单外的页签：同样回错误。
        let bad_tab = handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"o3","action":"open","view":"list","tab":"done"}"#,
        );
        let parsed: Value = serde_json::from_str(&bad_tab).unwrap();
        assert_eq!(parsed["ok"], false);
        assert!(
            parsed["error"].as_str().unwrap().contains("页签"),
            "{parsed}"
        );

        // 不给参数（打开主界面按上次落点）：参数合法，走到「未就绪」这一步。
        let no_args = handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"o4","action":"open"}"#,
        );
        let parsed: Value = serde_json::from_str(&no_args).unwrap();
        assert!(
            parsed["error"].as_str().unwrap().contains("就绪"),
            "{parsed}"
        );

        // 空串与带前后空格的合法名：校验按「不指定 / 合法名」放行（同 win.rs
        // 的落点清洗口径），走到「未就绪」这一步，而不是被当无效值拦截。
        for (label, body) in [
            (
                "空串视图",
                r#"{"v":1,"kind":"command","id":"o5","action":"open","view":"","tab":""}"#,
            ),
            (
                "带空格合法名",
                r#"{"v":1,"kind":"command","id":"o6","action":"open","view":" list ","tab":" history "}"#,
            ),
        ] {
            let out = handle_line(&state, body);
            let parsed: Value = serde_json::from_str(&out).unwrap();
            assert!(
                parsed["error"].as_str().unwrap().contains("就绪"),
                "{label} 应放行到落点计算，实际 {parsed}"
            );
        }
    }

    /// list 指令的三区工作台行为：改走主界面「列表 · 待处理」（此处验证
    /// 指令仍回成功与条数——落点切换在 win::open_main 里，界面句柄缺席时
    /// state 侧退回旧列表视图，行为不炸）。
    #[test]
    fn list_action_still_reports_count() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let state = AppState::new(tx);
        *state.settings.lock().unwrap() = crate::settings::Settings::default();
        let out = handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"l1","action":"list"}"#,
        );
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["count"], 0);
    }

    #[test]
    fn status_pause_and_meeting_actions_work() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let state = AppState::new(tx);

        let paused = handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"p1","action":"pause","paused":true}"#,
        );
        let parsed: Value = serde_json::from_str(&paused).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["paused"], true);

        let meeting = handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"m1","action":"meeting","minutes":30}"#,
        );
        let parsed: Value = serde_json::from_str(&meeting).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["meeting"], true);
        assert!(parsed["meeting_remaining_secs"].as_u64().unwrap_or(0) > 1700);

        let status = handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"s1","action":"status"}"#,
        );
        let parsed: Value = serde_json::from_str(&status).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["paused"], true);
        assert_eq!(parsed["meeting"], true);
        assert!(parsed.get("dnd_active").is_some());
        assert!(parsed.get("quiet_active").is_some());

        let resumed = handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"p2","action":"pause"}"#,
        );
        let parsed: Value = serde_json::from_str(&resumed).unwrap();
        assert_eq!(parsed["paused"], false);

        let off = handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"m2","action":"meeting","minutes":0}"#,
        );
        let parsed: Value = serde_json::from_str(&off).unwrap();
        assert_eq!(parsed["meeting"], false);
        assert!(parsed["meeting_remaining_secs"].is_null());
    }

    #[test]
    fn snooze_action_snoozes_and_reports_in_status() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let state = AppState::new(tx);
        *state.settings.lock().unwrap() = crate::settings::Settings::default();
        let temp_dir =
            std::env::temp_dir().join(format!("agentbell-pipe-snooze-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        *state.history_file.lock().unwrap() = temp_dir.join("reminders.jsonl");

        let empty = handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"sn0","action":"snooze","minutes":5}"#,
        );
        let parsed: Value = serde_json::from_str(&empty).unwrap();
        assert_eq!(parsed["ok"], false);

        state.handle_event(
            json!({
                "kind": "event",
                "agent": "codex",
                "event": "needs_input",
                "session_id": "s-pipe-snz",
                "title_hint": "待确认",
            }),
            EventOrigin::Live,
        );
        let ok = handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"sn1","action":"snooze","minutes":10}"#,
        );
        let parsed: Value = serde_json::from_str(&ok).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["minutes"], 10);
        assert_eq!(parsed["snoozed"], 1);

        let status = handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"s2","action":"status"}"#,
        );
        let parsed: Value = serde_json::from_str(&status).unwrap();
        assert_eq!(parsed["snoozed"], 1);

        state.handle_event(
            json!({
                "kind": "event",
                "agent": "codex",
                "event": "needs_input",
                "session_id": "s-pipe-snz-2",
                "title_hint": "指定暂缓",
            }),
            EventOrigin::Live,
        );
        let target_id = state.pending_items()[0].id.clone();
        let targeted = handle_line(
            &state,
            &json!({
                "v": 1,
                "kind": "command",
                "id": "sn2",
                "action": "snooze",
                "target_id": target_id,
                "minutes": 7,
            })
            .to_string(),
        );
        let parsed: Value = serde_json::from_str(&targeted).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["snoozed_id"], target_id);
        assert_eq!(parsed["minutes"], 7);
        assert_eq!(parsed["snoozed"], 2);
        assert!(parsed["wake_at"].as_str().is_some());

        let status2 = handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"s3","action":"status"}"#,
        );
        let parsed: Value = serde_json::from_str(&status2).unwrap();
        assert_eq!(parsed["snoozed_items"].as_array().unwrap().len(), 2);

        let wake_one = handle_line(
            &state,
            &json!({
                "v": 1,
                "kind": "command",
                "id": "w1",
                "action": "wake",
                "target_id": target_id,
            })
            .to_string(),
        );
        let parsed: Value = serde_json::from_str(&wake_one).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["woken"], 1);
        assert_eq!(parsed["snoozed"], 1);

        let wake_all = handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"w2","action":"wake"}"#,
        );
        let parsed: Value = serde_json::from_str(&wake_all).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["woken"], 1);
        assert_eq!(parsed["snoozed"], 0);

        let wake_empty = handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"w3","action":"wake"}"#,
        );
        let parsed: Value = serde_json::from_str(&wake_empty).unwrap();
        assert_eq!(parsed["ok"], false);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn log_sanitizes_control_chars_truncates_and_rotates() {
        let dir = std::env::temp_dir().join(format!("agentbell-log-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("gui.log");

        let huge = format!("line1\r\nline2\t{}", "x".repeat(MAX_LOG_LINE_CHARS + 200));
        append_log_line_to(&path, 80, &huge);
        let first = std::fs::read_to_string(&path).unwrap();
        assert_eq!(first.lines().count(), 1);
        assert!(first.contains("line1  line2 "));
        assert!(first.chars().count() < MAX_LOG_LINE_CHARS + 40);

        append_log_line_to(&path, 80, "after-rotate");
        let rotated = dir.join("gui.log.1");
        assert!(rotated.exists());
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("after-rotate"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ack_one_trims_target_and_reports_found_and_pending() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let state = AppState::new(tx);

        let blank = handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"a0","action":"ack_one","target_id":"   "}"#,
        );
        let parsed: Value = serde_json::from_str(&blank).unwrap();
        assert_eq!(parsed["ok"], false);

        let missing = handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"a1","action":"ack_one","target_id":"no-such-id"}"#,
        );
        let parsed: Value = serde_json::from_str(&missing).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["found"], false);
        assert_eq!(parsed["pending"], 0);

        state.handle_event(
            json!({
                "kind": "event",
                "agent": "codex",
                "event": "needs_input",
                "session_id": "s-pipe-ack",
                "title_hint": "待确认项",
            }),
            EventOrigin::Live,
        );
        let rid = state.pending_items()[0].id.clone();
        let acked = handle_line(
            &state,
            &json!({
                "v": 1,
                "kind": "command",
                "id": "a2",
                "action": "ack_one",
                "target_id": format!(" {rid} "),
            })
            .to_string(),
        );
        let parsed: Value = serde_json::from_str(&acked).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["found"], true);
        assert_eq!(parsed["pending"], 0);
    }

    #[test]
    fn ipc_command_rejects_invalid_param_types_and_bounds() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let state = AppState::new(tx);

        for body in [
            r#"{"v":1,"kind":"command","id":"m1","action":"mute","minutes":-5}"#,
            r#"{"v":1,"kind":"command","id":"m2","action":"mute","minutes":"30"}"#,
        ] {
            let parsed: Value = serde_json::from_str(&handle_line(&state, body)).unwrap();
            assert_eq!(parsed["ok"], false, "{body} => {parsed}");
            assert!(!state.is_muted());
        }
        let toggled: Value = serde_json::from_str(&handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"m3","action":"mute","minutes":null}"#,
        ))
        .unwrap();
        assert_eq!(toggled["ok"], true);
        assert!(state.is_muted());
        state.mute_for_minutes(0);

        let bad_pause: Value = serde_json::from_str(&handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"p1","action":"pause","paused":"true"}"#,
        ))
        .unwrap();
        assert_eq!(bad_pause["ok"], false);
        assert!(!state.paused_active());

        let bad_meeting: Value = serde_json::from_str(&handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"mt1","action":"meeting","minutes":-1}"#,
        ))
        .unwrap();
        assert_eq!(bad_meeting["ok"], false);
        assert!(!state.meeting_active());

        for body in [
            r#"{"v":1,"kind":"command","id":"o1","action":"open","view":123}"#,
            r#"{"v":1,"kind":"command","id":"o2","action":"open","tab":true}"#,
            r#"{"v":1,"kind":"command","id":"w1","action":"wake","target_id":123}"#,
        ] {
            let parsed: Value = serde_json::from_str(&handle_line(&state, body)).unwrap();
            assert_eq!(parsed["ok"], false, "{body} => {parsed}");
        }

        state.handle_event(
            json!({
                "kind": "event",
                "agent": "codex",
                "event": "needs_input",
                "session_id": "s-pipe-strict",
                "title_hint": "校验测试",
            }),
            EventOrigin::Live,
        );
        for body in [
            r#"{"v":1,"kind":"command","id":"s1","action":"snooze","minutes":0}"#,
            r#"{"v":1,"kind":"command","id":"s2","action":"snooze","minutes":1441}"#,
            r#"{"v":1,"kind":"command","id":"s3","action":"snooze","minutes":-5}"#,
            r#"{"v":1,"kind":"command","id":"s4","action":"snooze","target_id":123}"#,
        ] {
            let parsed: Value = serde_json::from_str(&handle_line(&state, body)).unwrap();
            assert_eq!(parsed["ok"], false, "{body} => {parsed}");
        }
        assert_eq!(state.pending(), 1);

        let ok_snooze: Value = serde_json::from_str(&handle_line(
            &state,
            r#"{"v":1,"kind":"command","id":"s5","action":"snooze","minutes":5}"#,
        ))
        .unwrap();
        assert_eq!(ok_snooze["ok"], true);
        assert_eq!(ok_snooze["snoozed"], 1);
        assert_eq!(ok_snooze["pending"], 0);
    }

    #[test]
    fn append_log_line_to_skips_non_regular_path() {
        let dir =
            std::env::temp_dir().join(format!("agentbell-log-nonreg-{}", uuid::Uuid::new_v4()));
        let target = dir.join("gui.log");
        std::fs::create_dir_all(&target).unwrap();
        append_log_line_to(&target, 16, "should-skip");
        assert!(target.is_dir());
        assert!(!dir.join("gui.log.1").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
