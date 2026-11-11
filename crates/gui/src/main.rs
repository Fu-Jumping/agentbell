#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod pipe;
mod state;
mod win;

use state::AppState;
use tauri::Manager;

fn main() {
    if !win::acquire_single_instance() {
        return;
    }

    let (audio_tx, audio_rx) = std::sync::mpsc::channel();
    audio::spawn(audio_rx);
    let state = AppState::new(audio_tx);

    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            win::ack,
            win::ack_one,
            win::dismiss,
            win::dismiss_view,
            win::open_project,
            win::resize_card
        ])
        .setup(move |app| {
            let _ = state.app.set(app.handle().clone());
            app.manage(state.clone());
            win::create_card_window(app.handle())?;
            win::create_tray(app.handle(), state.clone())?;
            // 先补发后台未运行期间积压的提醒，再开始接收新事件。
            replay_spool(&state);
            pipe::spawn(state.clone());
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("AgentBell 启动失败");
}

/// 读取 spool 目录里 CLI 落盘的事件，逐条弹出后删除文件。
/// 文件名以时间戳开头，字典序即时间序。
fn replay_spool(state: &AppState) {
    let dir = agentbell_core::paths::spool_dir();
    let mut files: Vec<std::path::PathBuf> = match std::fs::read_dir(&dir) {
        Ok(entries) => entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.extension().and_then(|e| e.to_str()) == Some("json")
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| !n.ends_with(".bad"))
                        .unwrap_or(false)
            })
            .collect(),
        Err(_) => return,
    };
    files.sort();
    let mut replayed = 0usize;
    for path in files {
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(_) => continue,
        };
        match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(payload) => {
                state.handle_event(payload);
                replayed += 1;
            }
            Err(_) => {
                // 损坏文件改名留档，不反复尝试。
                let _ = std::fs::rename(&path, path.with_extension("json.bad"));
                continue;
            }
        }
        let _ = std::fs::remove_file(&path);
    }
    if replayed > 0 {
        pipe::log(&format!("replayed {replayed} spool events"));
    }
}
