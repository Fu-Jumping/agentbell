#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod history;
mod indicators;
mod lang;
mod mainui;
mod pipe;
mod quota;
mod settings;
mod sound;
mod state;
mod win;

use crate::settings::Settings;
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
        // Windows 系统通知插件（4.3）：提醒形式选「系统通知」时由它发出
        // 系统样式的通知条（右下角滑出，自动留在通知中心）。
        .plugin(tauri_plugin_notification::init())
        // 全局快捷键插件（本批）：与通知插件同一套接法（依赖 + 入口注册 +
        // capabilities 权限），负责「焦点不在本程序也能按」的系统级键位。
        // 绑哪些键、各触发什么动作由设置决定，启动与改动时经
        // AppState::sync_hotkeys 挂载；这里只放一个统一的分发口：
        // 按下沿触发对应动作，松开沿忽略（Windows 会按/抬各报一次）。
        .plugin({
            let state = state.clone();
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |_app, shortcut, event| {
                    if event.state == tauri_plugin_global_shortcut::ShortcutState::Pressed {
                        state.dispatch_hotkey(*shortcut);
                    }
                })
                .build()
        })
        .invoke_handler(tauri::generate_handler![
            win::ack,
            win::ack_click,
            win::ack_one,
            win::snooze_card,
            win::dismiss,
            win::dismiss_view,
            win::card_blank_click,
            win::open_session,
            win::open_history_entry,
            win::resize_card,
            win::mask_ack,
            win::mask_open,
            win::mask_back,
            win::mask_snooze,
            indicators::capsule_open_list,
            // 主界面（三区工作台）的数据与操作接口：概览 / 列表 / 设置三区
            // 共用的取数与操作命令，全部不碰右下角角落卡片。
            mainui::main_pending,
            mainui::main_snooze,
            mainui::main_wake_snoozed,
            mainui::main_history,
            mainui::main_agents_projects,
            mainui::main_quota,
            mainui::main_activity_stats,
            mainui::main_health_summary,
            mainui::main_repair_history,
            mainui::main_diagnostics_text,
            mainui::main_ack,
            mainui::main_ack_all,
            mainui::main_open_session,
            mainui::main_open_history_entry,
            mainui::main_show_last,
            mainui::main_mute,
            mainui::main_set_meeting,
            settings::get_settings,
            settings::save_settings,
            settings::reset_settings,
            settings::clear_history,
            settings::export_settings,
            settings::import_settings,
            settings::export_history_csv,
            settings::export_history_json,
            settings::export_history_markdown,
            settings::apply_settings_preset,
            settings::hotkey_status,
            settings::screen_setup,
            settings::connected_agents,
            settings::connected_projects,
            settings::pick_sound_file,
            settings::preview_sound,
            settings::preview_voice,
            settings::open_history_view,
            settings::open_data_folder,
            settings::list_voices,
            settings::get_settings_ui,
            settings::save_settings_ui,
            settings::settings_status,
            settings::settings_toggle_pause,
            settings::settings_toggle_mute,
            settings::settings_open_pending_list,
            settings::send_test
        ])
        // 设置窗口关掉即销毁：关闭前记下它的大小、位置与最大化状态，下次打开
        // 照原样恢复（记忆只在本次运行期间，不落盘）。
        .on_window_event(|window, event| {
            if window.label() == "settings" {
                if let tauri::WindowEvent::CloseRequested { .. } = event {
                    win::remember_settings_window(window);
                }
            }
        })
        .setup(move |app| {
            let _ = state.app.set(app.handle().clone());
            app.manage(state.clone());
            win::create_card_window(app.handle())?;
            // 常驻指示器窗口（边缘光晕 / 悬浮胶囊，4.2 / 4.5）：随启动创建并
            // 隐藏待命，开关与状态变化时按需显示。
            indicators::create_windows(app.handle());
            // 全屏聚焦遮罩窗口（4.7）：同样随启动创建并隐藏待命，重要提醒
            // 超时升级时盖满主屏工作区。创建失败只记流水账，不阻断启动——
            // 遮罩是可选的最后一级干预，少它不该影响提醒主链路。
            if let Err(err) = win::create_mask_window(app.handle(), &state) {
                pipe::log(&format!("create mask window failed: {err}"));
            }
            // 提醒界面主题（形态细节 3）：启动即把当前档推给卡片/细横条、遮罩与
            // 胶囊三个自绘页面，跟随系统/深色/浅色都从这里起步；设置页换档时
            // 同样即时推送，无需重启。
            win::apply_ui_theme(&state);
            win::create_tray(app.handle(), state.clone())?;
            // 历史留底按保留天数清理（本次任务 1）：程序启动先清一遍过期条目，
            // 之后每天首次入账再清。
            state.history_prune_at_startup();
            // 先启动通信管道（避免启动补发期间到达的新事件误落盘错过），
            // 再在后台补发积压提醒，不阻塞界面初始化。
            pipe::spawn(state.clone());
            {
                let replay_state = state.clone();
                std::thread::Builder::new()
                    .name("agentbell-replay".into())
                    .spawn(move || replay_spool(&replay_state))
                    .ok();
            }
            // 全局快捷键（本批）：按启动时的设置把启用的键位挂上；键位被系统
            // 或其他程序占用时只记流水账，不阻断启动，设置页标注「键位被占用」。
            state.sync_hotkeys();
            // 回到对话自动清卡（1.3 第 3 条）：开着时轮询会话线索目录，
            // 用户在某个对话发出新指令后几秒内清掉它的待处理卡片。
            AppState::spawn_back_to_chat_watcher(&state);
            // 配额用量告警（1.3 第 5 条）：开着时定时读本机 Codex 会话文件里的
            // 限额快照，额度跌破两成、一成时各发一条用量告警。
            quota::spawn_usage_watcher(&state);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("AgentBell 启动失败")
        .run(|_app, event| {
            // 全局快捷键退出解绑（本批）：退出时把挂着的键位全部还回去，
            // 不留占着组合键的空壳（进程退出系统也会回收，这里显式走一遍
            // 保证干净退出；解绑失败不影响退出）。
            if let tauri::RunEvent::Exit = event {
                use tauri_plugin_global_shortcut::GlobalShortcutExt;
                let _ = _app.global_shortcut().unregister_all();
                settings::flush_pending_saves();
                win::release_single_instance();
                pipe::cleanup_endpoint();
            }
        });
}

/// 通报类积压（级别 1：任务完成之类）的默认保留时长：超过就丢弃，不补发——
/// 重启或久未打开后台后才看到的通知已是旧闻，逐条翻卡只会刷屏。
/// 需要用户确认的重要提醒（级别 ≥2）不受此限，积了多久都补发。
/// 保留档可改（2.9）：普通通报可放宽到最近 12/24 小时或收紧到不补。
const REPLAY_NOTIFY_MAX_AGE_SECS: i64 = 60 * 60;

/// 积压事件按设置的补发策略判断（2.9）：
/// 「全不补」时一切积压都丢弃；「只补重要」时普通通报一律不补；
/// 默认策略下重要提醒积多久都补，普通通报按保留档决定补到多久之前。
/// 时间戳解析不了按刚发生处理，不误伤。
fn should_replay(payload: &serde_json::Value, settings: &Settings) -> bool {
    use crate::settings::{NotifyReplayWindow, ReplayMode};
    match settings.replay_mode {
        ReplayMode::None => return false,
        ReplayMode::ImportantOnly => return replay_level(payload) >= 2,
        ReplayMode::Normal => {}
    }
    if replay_level(payload) >= 2 {
        return true;
    }
    let max_age_secs = match settings.notify_replay_window {
        NotifyReplayWindow::Off => return false,
        NotifyReplayWindow::OneHour => REPLAY_NOTIFY_MAX_AGE_SECS,
        NotifyReplayWindow::TwelveHours => 12 * 60 * 60,
        NotifyReplayWindow::TwentyFourHours => 24 * 60 * 60,
    };
    let occurred_at = payload
        .get("occurred_at")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    occurred_age_secs(occurred_at) <= max_age_secs
}

/// 积压事件按提醒级别归类：与 handle_event 同样的归类规则，
/// 未知的 event 类型按通报处理。
fn replay_level(payload: &serde_json::Value) -> u8 {
    let raw_event = payload
        .get("event")
        .and_then(|v| v.as_str())
        .unwrap_or("notify");
    let event = if matches!(
        raw_event,
        "completed" | "needs_input" | "error" | "notify" | "usage"
    ) {
        raw_event
    } else {
        "notify"
    };
    agentbell_core::event::level_for(event)
}

/// 读取 spool 目录里 CLI 落盘的事件，逐条弹出后删除文件。
/// 文件名以时间戳开头，字典序即时间序。
fn replay_spool(state: &AppState) {
    replay_spool_from(&agentbell_core::paths::spool_dir(), state);
}

fn replay_spool_from(dir: &std::path::Path, state: &AppState) {
    // 补发策略取启动那一刻的设置快照，整个补发过程按同一份标准执行。
    let settings = crate::state::lock_or_recover(&state.settings).clone();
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
                    && std::fs::symlink_metadata(p)
                        .map(|m| m.file_type().is_file())
                        .unwrap_or(false)
            })
            .collect(),
        Err(_) => return,
    };
    files.sort();
    let mut replayed = 0usize;
    let mut dropped = 0usize;
    for path in files {
        use std::io::Read;
        const MAX_SPOOL_BYTES: u64 = 256 * 1024;
        let mut buf = Vec::new();
        let Ok(file) = std::fs::File::open(&path) else {
            continue;
        };
        if !file.metadata().map(|m| m.is_file()).unwrap_or(false) {
            continue;
        }
        if file
            .take(MAX_SPOOL_BYTES + 1)
            .read_to_end(&mut buf)
            .is_err()
        {
            continue;
        }
        let parsed = if buf.len() > MAX_SPOOL_BYTES as usize {
            Err(())
        } else {
            serde_json::from_slice::<serde_json::Value>(&buf)
                .ok()
                .filter(serde_json::Value::is_object)
                .ok_or(())
        };
        match parsed {
            Ok(payload) => {
                if should_replay(&payload, &settings) {
                    state.handle_event(payload, EventOrigin::StartupReplay);
                    replayed += 1;
                } else {
                    let id = payload.get("id").and_then(|v| v.as_str()).unwrap_or("?");
                    crate::pipe::log(&format!("drop stale spool event id={id}"));
                    dropped += 1;
                }
            }
            Err(()) => {
                // 超限、非 UTF-8 或损坏文件统一改名留档（附唯一后缀防重名），不反复尝试。
                let bad = path.with_file_name(format!(
                    "{}.{}.bad",
                    path.file_name().unwrap_or_default().to_string_lossy(),
                    uuid::Uuid::new_v4().simple()
                ));
                let _ = std::fs::rename(&path, bad);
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
        let name = format!("{}-{id}.json", at.format("%Y%m%d%H%M%S%.3f"));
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
        // 历史留底指进同一个临时目录：测试里的提醒不混进真实历史，收尾一并清理。
        *state.history_file.lock().unwrap() = dir.join("reminders.jsonl");
        (dir, state, audio_rx)
    }

    /// 启动补发的积压提醒同样是入账：历史留底里应能找回补发的那几条。
    #[test]
    fn replayed_events_are_logged_to_history() {
        let (dir, state, _audio_rx) = replay_fixture();
        let now = chrono::Local::now();
        write_spool(
            &dir,
            now - chrono::Duration::minutes(90),
            "replay-hist-1",
            "needs_input",
            "补发留底验收重要",
        );
        write_spool(
            &dir,
            now - chrono::Duration::seconds(30),
            "replay-hist-2",
            "completed",
            "补发留底验收通报",
        );

        replay_spool_from(&dir, &state);

        let entries = state.history_entries();
        assert_eq!(entries.len(), 2, "补发入账的提醒应各留底一条");
        assert!(
            entries.iter().all(|e| e.id.starts_with("replay-hist")),
            "留底的是补发的那两条，实际 {entries:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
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
        assert_eq!(
            state.current_summary()["title"],
            json!("第二条积压的等输入")
        );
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

    // ---------------- 补发策略档位（2.9） ----------------

    /// 造一条积压事件的判断输入：指定事件类型与距今秒数。
    fn spool_payload(event: &str, age_secs: i64) -> serde_json::Value {
        let at = chrono::Local::now() - chrono::Duration::seconds(age_secs);
        json!({
            "event": event,
            "occurred_at": at.to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
        })
    }

    #[test]
    fn should_replay_follows_mode_and_window_steps() {
        // 默认策略：重要提醒积多久都补，普通通报只补最近 1 小时内的。
        let s = Settings::default();
        assert!(should_replay(&spool_payload("needs_input", 2 * 3600), &s));
        assert!(should_replay(&spool_payload("completed", 30), &s));
        assert!(!should_replay(&spool_payload("completed", 61 * 60), &s));

        // 只补重要：普通通报一律不补，重要照补。
        let s = Settings {
            replay_mode: crate::settings::ReplayMode::ImportantOnly,
            ..Settings::default()
        };
        assert!(!should_replay(&spool_payload("completed", 30), &s));
        assert!(should_replay(&spool_payload("needs_input", 2 * 3600), &s));

        // 全不补：连重要提醒也不补，只要程序重新打开后的新事件。
        let s = Settings {
            replay_mode: crate::settings::ReplayMode::None,
            ..Settings::default()
        };
        assert!(!should_replay(&spool_payload("needs_input", 30), &s));
        assert!(!should_replay(&spool_payload("completed", 30), &s));

        // 普通通报保留档：12/24 小时放宽、不补收紧；只影响普通通报，
        // 重要提醒不受保留档限制。
        let steps: [(crate::settings::NotifyReplayWindow, i64, bool); 4] = [
            (
                crate::settings::NotifyReplayWindow::TwelveHours,
                2 * 3600,
                true,
            ),
            (
                crate::settings::NotifyReplayWindow::TwentyFourHours,
                23 * 3600,
                true,
            ),
            (
                crate::settings::NotifyReplayWindow::TwentyFourHours,
                25 * 3600,
                false,
            ),
            (crate::settings::NotifyReplayWindow::Off, 30, false),
        ];
        for (window, age_secs, want) in steps {
            let s = Settings {
                notify_replay_window: window,
                ..Settings::default()
            };
            assert_eq!(
                should_replay(&spool_payload("completed", age_secs), &s),
                want,
                "window={window:?} age={age_secs}s"
            );
        }
        let s = Settings {
            notify_replay_window: crate::settings::NotifyReplayWindow::Off,
            ..Settings::default()
        };
        assert!(should_replay(&spool_payload("needs_input", 30 * 3600), &s));
    }

    /// 时间戳解析不了的积压事件按刚发生处理，不被任何保留档误伤。
    #[test]
    fn unparsable_timestamp_replays_like_fresh() {
        let s = Settings::default();
        assert!(should_replay(
            &json!({ "event": "completed", "occurred_at": "not-a-time" }),
            &s
        ));
        assert!(should_replay(&json!({ "event": "completed" }), &s));
        // 但「全不补」策略下仍不补。
        let s = Settings {
            replay_mode: crate::settings::ReplayMode::None,
            ..Settings::default()
        };
        assert!(!should_replay(&json!({ "event": "completed" }), &s));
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

    #[test]
    fn replay_spool_quarantines_non_utf8_and_oversized_files() {
        let (dir, state, _audio_rx) = replay_fixture();
        let bad_utf8 = dir.join("001-bad-utf8.json");
        std::fs::write(&bad_utf8, b"\xff\xfe{\"event\":\"completed\"}").unwrap();
        let oversized = dir.join("002-huge.json");
        std::fs::write(&oversized, vec![b'a'; 256 * 1024 + 8]).unwrap();

        replay_spool_from(&dir, &state);

        assert!(!bad_utf8.exists());
        assert!(!oversized.exists());
        let quarantined: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(quarantined.len(), 2, "{quarantined:?}");
        assert!(quarantined.iter().all(|n| n.ends_with(".bad")));
        assert!(quarantined
            .iter()
            .any(|n| n.starts_with("001-bad-utf8.json.")));
        assert!(quarantined.iter().any(|n| n.starts_with("002-huge.json.")));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replay_spool_quarantines_non_object_json() {
        let (dir, state, _audio_rx) = replay_fixture();
        let null_file = dir.join("001-null.json");
        let arr_file = dir.join("002-array.json");
        std::fs::write(&null_file, b"null").unwrap();
        std::fs::write(&arr_file, b"[1,2,3]").unwrap();

        replay_spool_from(&dir, &state);

        assert!(!null_file.exists());
        assert!(!arr_file.exists());
        assert_eq!(state.pending(), 0);
        assert!(state.current_summary().is_null());
        assert!(state.history_entries().is_empty());
        let quarantined: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(quarantined.len(), 2, "{quarantined:?}");
        assert!(quarantined.iter().all(|n| n.ends_with(".bad")));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
