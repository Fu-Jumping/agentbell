#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod pipe;
mod settings;
mod sound;
mod state;
mod win;

use state::{occurred_age_secs, AppState, EventOrigin};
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
            win::open_session,
            win::resize_card,
            settings::get_settings,
            settings::save_settings,
            settings::pick_sound_file,
            settings::preview_sound,
            settings::list_voices,
            settings::resize_settings,
            settings::send_test,
            settings::close_settings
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

/// 通报类积压（级别 1：任务完成之类）超过这个时长就丢弃，不补发：
/// 重启或久未打开后台后才看到的通知已是旧闻，逐条翻卡只会刷屏。
/// 需要用户确认的重要提醒（级别 ≥2）不受此限，积了多久都补发。
const REPLAY_NOTIFY_MAX_AGE_SECS: i64 = 60 * 60;

/// 积压事件的补发策略：重要的不管多旧都补；纯通报只补最近一小时内的。
/// 时间戳解析不了按刚发生处理，不误伤。
fn should_replay(payload: &serde_json::Value) -> bool {
    // 与 handle_event 同样的归类：未知的 event 类型按通报处理。
    let raw_event = payload
        .get("event")
        .and_then(|v| v.as_str())
        .unwrap_or("notify");
    let event = if matches!(
        raw_event,
        "completed" | "needs_input" | "error" | "notify"
    ) {
        raw_event
    } else {
        "notify"
    };
    if agentbell_core::event::level_for(event) >= 2 {
        return true;
    }
    let occurred_at = payload
        .get("occurred_at")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    occurred_age_secs(occurred_at) <= REPLAY_NOTIFY_MAX_AGE_SECS
}

/// 读取 spool 目录里 CLI 落盘的事件，逐条弹出后删除文件。
/// 文件名以时间戳开头，字典序即时间序。
fn replay_spool(state: &AppState) {
    replay_spool_from(&agentbell_core::paths::spool_dir(), state);
}

fn replay_spool_from(dir: &std::path::Path, state: &AppState) {
    let mut files: Vec<std::path::PathBuf> = match std::fs::read_dir(dir) {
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
    let mut dropped = 0usize;
    for path in files {
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(_) => continue,
        };
        match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(payload) => {
                if should_replay(&payload) {
                    state.handle_event(payload, EventOrigin::StartupReplay);
                    replayed += 1;
                } else {
                    let id = payload.get("id").and_then(|v| v.as_str()).unwrap_or("?");
                    crate::pipe::log(&format!("drop stale spool event id={id}"));
                    dropped += 1;
                }
            }
            Err(_) => {
                // 损坏文件改名留档，不反复尝试。
                let _ = std::fs::rename(&path, path.with_extension("json.bad"));
                continue;
            }
        }
        let _ = std::fs::remove_file(&path);
    }
    if replayed > 0 || dropped > 0 {
        pipe::log(&format!(
            "replayed {replayed} spool events, dropped {dropped} stale"
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use serde_json::json;
    use std::sync::mpsc::{self, TryRecvError};

    /// 在临时目录写一条积压事件，文件名按给定时刻生成（字典序即时间序）。
    fn write_spool(
        dir: &std::path::Path,
        at: chrono::DateTime<chrono::Local>,
        id: &str,
        event: &str,
        title: &str,
    ) -> std::path::PathBuf {
        let name = format!(
            "{}-{id}.json",
            at.format("%Y%m%d%H%M%S%.3f")
        );
        let path = dir.join(name);
        std::fs::write(
            &path,
            serde_json::to_string(&json!({
                "v": 1,
                "kind": "event",
                "id": id,
                "source": "cli",
                "agent": "workbuddy",
                "event": event,
                "session_id": format!("replay-session-{id}"),
                "title_hint": title,
                "occurred_at": at.to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
            }))
            .unwrap(),
        )
        .unwrap();
        path
    }

    fn replay_fixture() -> (
        std::path::PathBuf,
        std::sync::Arc<AppState>,
        std::sync::mpsc::Receiver<crate::audio::AudioJob>,
    ) {
        let dir =
            std::env::temp_dir().join(format!("agentbell-replay-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (audio_tx, audio_rx) = mpsc::channel();
        let state = AppState::new(audio_tx);
        *state.settings.lock().unwrap() = Settings::default();
        (dir, state, audio_rx)
    }

    #[test]
    fn replay_spool_keeps_important_without_audio() {
        let (dir, state, audio_rx) = replay_fixture();
        let now = chrono::Local::now();
        // 两条 2 小时前的「等你输入」：积了多久都该补发，只是不出声。
        let first = write_spool(
            &dir,
            now - chrono::Duration::minutes(121),
            "replay-old-first",
            "needs_input",
            "第一条积压的等输入",
        );
        let second = write_spool(
            &dir,
            now - chrono::Duration::minutes(120),
            "replay-old-second",
            "needs_input",
            "第二条积压的等输入",
        );

        replay_spool_from(&dir, &state);

        assert_eq!(state.pending(), 2);
        assert_eq!(state.current_summary()["id"], json!("replay-old-second"));
        assert_eq!(state.current_summary()["title"], json!("第二条积压的等输入"));
        assert_eq!(
            state.last.lock().unwrap().as_ref().unwrap().id,
            "replay-old-second"
        );
        assert!(!first.exists());
        assert!(!second.exists());
        let audio = audio_rx.try_recv();
        assert!(
            matches!(audio, Err(TryRecvError::Empty)),
            "启动补发不应生成音频任务，实际收到 {audio:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replay_spool_drops_stale_notify_but_keeps_fresh() {
        let (dir, state, audio_rx) = replay_fixture();
        let now = chrono::Local::now();
        // 2 小时前的通报：丢弃，不弹卡；刚发生的通报：照常补发。
        let stale = write_spool(
            &dir,
            now - chrono::Duration::minutes(121),
            "replay-stale-notify",
            "completed",
            "久远的工作完成通报",
        );
        let fresh = write_spool(
            &dir,
            now - chrono::Duration::seconds(30),
            "replay-fresh-notify",
            "completed",
            "刚完成的工作通报",
        );

        replay_spool_from(&dir, &state);

        assert_eq!(state.pending(), 0, "通报类不进未确认清单");
        assert_eq!(state.current_summary()["id"], json!("replay-fresh-notify"));
        assert!(!stale.exists(), "过期通报的积压文件应被删除");
        assert!(!fresh.exists());
        let audio = audio_rx.try_recv();
        assert!(
            matches!(audio, Err(TryRecvError::Empty)),
            "启动补发不应生成音频任务，实际收到 {audio:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
