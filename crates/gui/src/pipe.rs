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
                    // 三区工作台：list 指令改为打开主界面「列表 · 待处理」页签
                    // （与 agentbell-cli open list pending 等价）。
                    state.open_pending_list();
                    json!({"v": 1, "id": id, "ok": true, "count": state.pending()}).to_string()
                }
                // 三区工作台：打开主界面并落到指定视图/页签（agentbell-cli open
                // 走这里）。视图与页签只认固定名单，空/缺省＝按上次停留的落点。
                "open" => {
                    let view = payload.get("view").and_then(|v| v.as_str());
                    let tab = payload.get("tab").and_then(|v| v.as_str());
                    if let Err(err) = crate::win::check_open_args(view, tab) {
                        json!({"v": 1, "id": id, "ok": false, "error": err}).to_string()
                    } else if let Some(app) = state.app.get() {
                        crate::win::open_main(app, view, tab);
                        json!({"v": 1, "id": id, "ok": true}).to_string()
                    } else {
                        json!({"v": 1, "id": id, "ok": false, "error": "后台界面还没就绪，稍后再试"}).to_string()
                    }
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

#[cfg(test)]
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
        *state.settings.lock().unwrap() = crate::settings::Settings::default();

        // 名单内的组合：参数合法，但测试环境没有界面句柄，如实回「未就绪」。
        let ok_view = handle_line(&state, r#"{"v":1,"kind":"command","id":"o1","action":"open","view":"list","tab":"history"}"#);
        let parsed: Value = serde_json::from_str(&ok_view).unwrap();
        assert_eq!(parsed["ok"], false);
        assert!(parsed["error"].as_str().unwrap().contains("就绪"), "合法参数但无句柄，回未就绪：{parsed}");

        // 名单外的视图：直接回错误并指出名单。
        let bad_view = handle_line(&state, r#"{"v":1,"kind":"command","id":"o2","action":"open","view":"home"}"#);
        let parsed: Value = serde_json::from_str(&bad_view).unwrap();
        assert_eq!(parsed["ok"], false);
        assert!(parsed["error"].as_str().unwrap().contains("视图"), "{parsed}");

        // 名单外的页签：同样回错误。
        let bad_tab = handle_line(&state, r#"{"v":1,"kind":"command","id":"o3","action":"open","view":"list","tab":"done"}"#);
        let parsed: Value = serde_json::from_str(&bad_tab).unwrap();
        assert_eq!(parsed["ok"], false);
        assert!(parsed["error"].as_str().unwrap().contains("页签"), "{parsed}");

        // 不给参数（打开主界面按上次落点）：参数合法，走到「未就绪」这一步。
        let no_args = handle_line(&state, r#"{"v":1,"kind":"command","id":"o4","action":"open"}"#);
        let parsed: Value = serde_json::from_str(&no_args).unwrap();
        assert!(parsed["error"].as_str().unwrap().contains("就绪"), "{parsed}");

        // 空串与带前后空格的合法名：校验按「不指定 / 合法名」放行（同 win.rs
        // 的落点清洗口径），走到「未就绪」这一步，而不是被当无效值拦截。
        for (label, body) in [
            ("空串视图", r#"{"v":1,"kind":"command","id":"o5","action":"open","view":"","tab":""}"#),
            ("带空格合法名", r#"{"v":1,"kind":"command","id":"o6","action":"open","view":" list ","tab":" history "}"#),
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
        let out = handle_line(&state, r#"{"v":1,"kind":"command","id":"l1","action":"list"}"#);
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["count"], 0);
    }
}
