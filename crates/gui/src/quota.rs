//! 配额用量告警（1.3 第 5 条）：后台定时读本机 Codex 会话文件里的限额快照，
//! 额度首次跌破 20% 与首次跌破 10% 时各发一条「用量告警」提醒（普通级别）。
//! 数据源与判定逻辑都在 core::usage，这里只负责轮询与接线。
//!
//! 扫描只读本机文件、不联网；同一窗口期每档只报一次（武装状态落盘，
//! 重启不重报），窗口重置后自动重新武装。开关默认关，由设置页打开。

use agentbell_core::usage;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::state::{AppState, EventOrigin};

/// 轮询循环：按设置的间隔档（5/15/30 分钟）扫描一次。启动后先扫一轮，
/// 这样刚打开开关的下一轮扫描前就能看到当前额度；扫描失败静默，下一轮重试。
pub fn spawn_usage_watcher(state: &Arc<AppState>) {
    let state = state.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            poll_quota_once(&state);
            let mins = {
                let s = state.settings.lock().unwrap();
                s.usage_poll_mins.max(1)
            };
            tokio::time::sleep(Duration::from_secs(u64::from(mins) * 60)).await;
        }
    });
}

/// 实际的一轮扫描：目录与落盘位置取真实数据目录，测试走 [`poll_quota_from`]。
pub fn poll_quota_once(state: &AppState) {
    let Some(dir) = usage::codex_sessions_dir() else {
        return;
    };
    poll_quota_from(
        state,
        &dir,
        &usage::quota_state_path(),
        chrono::Utc::now().timestamp(),
    );
}

/// 一轮扫描的完整流程（目录与落盘位置可注入，便于自动检查）：
/// 开关关着或扫不到有效快照就整轮不动；扫到了逐窗口评估，命中的窗口各发
/// 一条事件（走标准入账链路：弹卡、留底、角标计数、发声全照常），
/// 只要发过至少一条就把武装状态写回磁盘。
/// 返回发出的载荷列表（测试用来看「发了什么」）。
pub fn poll_quota_from(
    state: &AppState,
    sessions_dir: &Path,
    states_path: &Path,
    now_unix: i64,
) -> Vec<serde_json::Value> {
    let enabled = {
        let s = state.settings.lock().unwrap();
        s.usage_alert
    };
    if !enabled {
        return Vec::new();
    }
    let Some(snapshot) = usage::scan_codex_quota(sessions_dir) else {
        return Vec::new();
    };
    let mut fired = Vec::new();
    {
        let mut states = state.quota_alerts.lock().unwrap();
        for window in &snapshot.windows {
            let remaining = usage::remaining_percent(window, now_unix);
            let key = usage::state_key(snapshot.agent, window.label);
            let Some(tier) = usage::evaluate_window(
                states.entry(key).or_default(),
                remaining,
                window.resets_at,
            ) else {
                continue;
            };
            fired.push(usage::quota_event_payload(
                snapshot.agent,
                window,
                tier,
                remaining,
                now_unix,
            ));
        }
    }
    if !fired.is_empty() {
        let states = state.quota_alerts.lock().unwrap();
        usage::save_quota_states(states_path, &states);
    }
    for payload in &fired {
        state.handle_event(payload.clone(), EventOrigin::Live);
    }
    if !fired.is_empty() {
        crate::pipe::log(&format!(
            "quota alerts fired count={} agent={}",
            fired.len(),
            snapshot.agent
        ));
    }
    fired
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use std::collections::HashMap;
    use std::io::Write;

    const NOW: i64 = 1_800_000_000;

    /// 造一个测试用后台状态：设置指到临时目录，历史留底不混进真实文件。
    fn fixture(dir: &Path) -> Arc<AppState> {
        let (audio_tx, _audio_rx) = std::sync::mpsc::channel();
        let state = AppState::new(audio_tx);
        let mut settings = Settings::default();
        settings.usage_alert = true;
        *state.settings.lock().unwrap() = settings;
        *state.history_file.lock().unwrap() = dir.join("reminders.jsonl");
        {
            state
                .quota_alerts
                .lock()
                .unwrap()
                .clear();
        }
        state
    }

    /// 在临时会话目录里写一份带限额快照的 Codex 会话文件。
    fn write_snapshot(
        dir: &Path,
        primary_used: f64,
        secondary_used: f64,
        resets: i64,
    ) {
        let day = dir.join("2026").join("11").join("28");
        std::fs::create_dir_all(&day).unwrap();
        let mut file = std::fs::File::create(day.join("rollout-test.jsonl")).unwrap();
        writeln!(
            file,
            r#"{{"timestamp":"2026-11-28T10:00:00.000Z","type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"primary":{{"used_percent":{primary_used},"window_minutes":300,"resets_at":{resets}}},"secondary":{{"used_percent":{secondary_used},"window_minutes":10080,"resets_at":{}}}}}}}}}"#,
            resets + 500
        )
        .unwrap();
    }

    #[test]
    fn poll_fires_usage_alert_and_persists_state() {
        let dir = std::env::temp_dir().join(format!("agentbell-quota-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let sessions = dir.join("sessions");
        let states_path = dir.join("quota-state.json");
        let state = fixture(&dir);
        // 每周窗已用 93%（剩 7%），主窗满额：只应发每周窗一条 20% 档。
        write_snapshot(&sessions, 0.0, 93.0, NOW + 48 * 3600);

        let fired = poll_quota_from(&state, &sessions, &states_path, NOW);
        assert_eq!(fired.len(), 1, "只发每周窗一条，实际 {fired:?}");
        assert_eq!(fired[0]["event"], "usage");
        assert_eq!(fired[0]["agent"], "codex");
        assert_eq!(fired[0]["project"], "本机");
        let message = fired[0]["message"].as_str().unwrap();
        assert!(message.contains("每周额度剩余约 7%"), "{message}");
        assert!(message.contains("约 48 小时后重置"), "{message}");
        // 走了标准入账：历史留底里能找回这条用量告警。
        let history = state.history_entries();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].event_label, "用量告警");
        assert_eq!(history[0].level, 1);
        // 武装状态已落盘。
        let saved = usage::load_quota_states(&states_path);
        assert!(saved.get("codex|7d").map(|s| s.fired_20).unwrap_or(false));

        // 再扫一轮：同窗口期不重复报。
        let again = poll_quota_from(&state, &sessions, &states_path, NOW + 300);
        assert!(again.is_empty());
        assert_eq!(state.history_entries().len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn poll_rearms_after_window_reset() {
        let dir = std::env::temp_dir().join(format!("agentbell-quota-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let sessions = dir.join("sessions");
        let states_path = dir.join("quota-state.json");
        let state = fixture(&dir);
        // 主窗满额不动，每周窗剩 5%：只发每周窗一条 10% 档。
        write_snapshot(&sessions, 0.0, 95.0, NOW + 3600);
        let fired = poll_quota_from(&state, &sessions, &states_path, NOW);
        assert_eq!(fired.len(), 1, "只发每周窗一条，实际 {fired:?}");
        assert_eq!(fired[0]["session_id"], "adhoc-quota-codex-7d");

        // 新窗口（重置时刻变了）写进来后重新武装：再次跌破 20% 会再报一条。
        // 第二次扫描的时刻取在旧窗口过期之后、新窗口过期之前。
        write_snapshot(&sessions, 0.0, 95.0, NOW + 8 * 24 * 3600);
        let refired = poll_quota_from(&state, &sessions, &states_path, NOW + 2 * 24 * 3600);
        assert_eq!(refired.len(), 1, "窗口重置后应重新武装并再报，实际 {refired:?}");
        assert_eq!(refired[0]["session_id"], "adhoc-quota-codex-7d");
        let saved = usage::load_quota_states(&states_path);
        let weekly = saved.get("codex|7d").unwrap();
        // 每周窗的重置时刻是快照里写的值加 500 秒（write_snapshot 里两窗错开）。
        assert_eq!(weekly.last_resets_at, NOW + 8 * 24 * 3600 + 500);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn poll_skips_when_disabled_or_no_data() {
        let dir = std::env::temp_dir().join(format!("agentbell-quota-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let sessions = dir.join("sessions");
        let states_path = dir.join("quota-state.json");
        let state = fixture(&dir);
        // 开关关着：不扫也不发。
        state.settings.lock().unwrap().usage_alert = false;
        write_snapshot(&sessions, 95.0, 95.0, NOW + 3600);
        assert!(poll_quota_from(&state, &sessions, &states_path, NOW).is_empty());

        // 开关开着但没有有效快照：同样不发。
        state.settings.lock().unwrap().usage_alert = true;
        std::fs::remove_dir_all(&sessions).unwrap();
        assert!(poll_quota_from(&state, &sessions, &states_path, NOW).is_empty());
        assert!(state.history_entries().is_empty());

        // 已有武装状态（模拟重启读回）：额度回升到满额不触发，也不误报。
        let mut states: HashMap<String, usage::WindowAlertState> = HashMap::new();
        states.insert(
            usage::state_key("codex", "7d"),
            usage::WindowAlertState {
                last_resets_at: NOW + 3600,
                fired_20: false,
                fired_10: false,
            },
        );
        *state.quota_alerts.lock().unwrap() = states;
        write_snapshot(&sessions, 0.0, 0.0, NOW + 3600);
        assert!(poll_quota_from(&state, &sessions, &states_path, NOW).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
