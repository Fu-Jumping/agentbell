use crate::state::{AppState, EventOrigin};
use agentbell_core::paths;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

pub fn spawn(state: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        server_loop(state).await;
    });
}

#[cfg(windows)]
async fn server_loop(state: Arc<AppState>) {
    let name = paths::pipe_name();
    let mut first = true;
    loop {
        let server = match tokio::net::windows::named_pipe::ServerOptions::new()
            .first_pipe_instance(first)
            .create(&name)
        {
            Ok(server) => server,
            Err(err) => {
                log(&format!("pipe create failed: {err}"));
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
        };
        first = false;

        if server.connect().await.is_err() {
            continue;
        }

        let state = state.clone();
        tauri::async_runtime::spawn(async move {
            let mut reader = BufReader::new(server);
            serve_connection(&state, &mut reader).await;
        });
    }
}

#[cfg(unix)]
async fn server_loop(state: Arc<AppState>) {
    let path = paths::socket_path();
    let _ = paths::ensure_dirs();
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
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let state = state.clone();
                tauri::async_runtime::spawn(async move {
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

/// 一问一答：读一行请求，回一行响应。
/// 整体限时限 5 秒：半连接/僵死客户端不会长期占用管道实例。
async fn serve_connection(
    state: &AppState,
    reader: &mut BufReader<impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>,
) {
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        let mut line = String::new();
        if reader.read_line(&mut line).await.is_ok() && !line.trim().is_empty() {
            let response = handle_line(state, line.trim());
            let _ = reader.write_all(format!("{response}\n").as_bytes()).await;
            let _ = reader.flush().await;
        }
    })
    .await;
}

fn handle_line(state: &AppState, line: &str) -> String {
    let payload: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(err) => {
            return json!({"v": 1, "ok": false, "error": format!("bad json: {err}")}).to_string();
        }
    };

    let kind = payload.get("kind").and_then(|v| v.as_str()).unwrap_or("");
    let id = payload.get("id").and_then(|v| v.as_str()).unwrap_or("");

    match kind {
        "event" => state.handle_event(payload, EventOrigin::Live).to_string(),
        "command" => {
            let action = payload.get("action").and_then(|v| v.as_str()).unwrap_or("");
            match action {
                "status" => json!({
                    "v": 1,
                    "id": id,
                    "ok": true,
                    "version": agentbell_core::VERSION,
                    "pending": state.pending(),
                    "pending_items": state.pending_summaries(),
                    "muted": state.is_muted(),
                    "mute_remaining_secs": state.mute_remaining_secs(),
                    "current": state.current_summary(),
                })
                .to_string(),
                "ack" | "dismiss" => {
                    state.ack_all(&format!("pipe:{action}"));
                    json!({"v": 1, "id": id, "ok": true}).to_string()
                }
                "ack_one" => {
                    let target = payload.get("target_id").and_then(|v| v.as_str()).unwrap_or("");
                    if target.is_empty() {
                        json!({"v": 1, "id": id, "ok": false, "error": "missing target_id"}).to_string()
                    } else {
                        state.dismiss(target, "pipe:ack_one");
                        json!({"v": 1, "id": id, "ok": true}).to_string()
                    }
                }
                "list" => {
                    state.open_pending_list();
                    json!({"v": 1, "id": id, "ok": true, "count": state.pending()}).to_string()
                }
                "mute" => {
                    let minutes = payload.get("minutes").and_then(|v| v.as_u64());
                    let remaining = match minutes {
                        Some(m) => state.mute_for_minutes(m),
                        None => {
                            state.toggle_mute();
                            state.mute_remaining_secs().unwrap_or(0)
                        }
                    };
                    json!({"v": 1, "id": id, "ok": true, "mute_remaining_secs": remaining}).to_string()
                }
                "unmute" => {
                    state.mute_for_minutes(0);
                    json!({"v": 1, "id": id, "ok": true, "muted": false}).to_string()
                }
                "test" => {
                    state.emit_test();
                    json!({"v": 1, "id": id, "ok": true}).to_string()
                }
                "show" => {
                    state.show_last();
                    json!({"v": 1, "id": id, "ok": true}).to_string()
                }
                "quit" => {
                    log("command quit");
                    if let Some(app) = state.app.get() {
                        app.exit(0);
                    }
                    json!({"v": 1, "id": id, "ok": true}).to_string()
                }
                _ => json!({"v": 1, "id": id, "ok": false, "error": "unknown action"}).to_string(),
            }
        }
        _ => json!({"v": 1, "ok": false, "error": "unknown kind"}).to_string(),
    }
}

pub fn log(message: &str) {
    let _ = paths::ensure_dirs();
    let line = format!("{} {message}\n", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
    let path = paths::logs_dir().join("gui.log");
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = file.write_all(line.as_bytes());
    }
}
