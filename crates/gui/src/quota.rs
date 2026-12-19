//! 配额用量告警（1.3 第 5 条）：后台定时读本机 Codex 会话文件里的限额快照，
//! 额度剩余首次跌破两档告警阈值（可在设置页自定，默认 20% 与 10%）时各发一条
//! 「用量告警」提醒（普通级别）。数据源与判定逻辑都在 core::usage，
//! 这里只负责轮询、按设置的盯守范围过滤窗口与接线。
//!
//! 扫描只读本机文件、不联网；同一窗口期每档只报一次（武装状态落盘，
//! 重启不重报），窗口重置后自动重新武装。开关默认关，由设置页打开；
//! 「盯哪些窗口」默认两个窗口都盯（现状行为），关掉的窗口不做告警
//! 也不参与武装状态。

use agentbell_core::usage;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::settings::UsageWindowScope;
use crate::state::{AppState, EventOrigin};

/// 「盯哪些窗口」的过滤口径：都盯（默认，现状）/只盯每周窗/只盯 5 小时窗。
/// 窗口短名与 core 扫描口径一致：`7d`＝每周窗、`5h`＝5 小时主窗。
fn usage_window_in_scope(scope: UsageWindowScope, label: &str) -> bool {
    match scope {
        UsageWindowScope::All => true,
        UsageWindowScope::Weekly => label == "7d",
        UsageWindowScope::FiveHour => label == "5h",
    }
}

/// 轮询循环：按设置的间隔档（5/15/30 分钟）扫描一次。启动后先扫一轮，
/// 这样刚打开开关的下一轮扫描前就能看到当前额度；扫描失败静默，下一轮重试。
pub fn spawn_usage_watcher(state: &Arc<AppState>) {
    let state = state.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let s_clone = state.clone();
            let _ = tokio::task::spawn_blocking(move || poll_quota_once(&s_clone)).await;
            let mins = {
                let s = crate::state::lock_or_recover(&state.settings);
                s.usage_poll_mins.max(1)
            };
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(u64::from(mins) * 60)) => {}
                _ = state.quota_notify.notified() => {}
            }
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
/// 开关关着或扫不到有效快照就整轮不动；扫到了按设置的盯守范围过滤窗口
/// （被关掉的窗口不评估、也不进武装状态表），剩下的逐窗口先判「额度重置
/// 恢复提醒」（第 6 波 quota-reset-notify：本周期告警过、已到记录的重置时刻、
/// 还没通知过，就发一次「额度已重置」），再用当前两档阈值评估告警，
/// 命中的窗口各发一条事件（走标准入账链路：弹卡、留底、角标计数、发声全照常），
/// 只要发过至少一条就把武装状态写回磁盘。
/// 返回发出的载荷列表（测试用来看「发了什么」）。
pub fn poll_quota_from(
    state: &AppState,
    sessions_dir: &Path,
    states_path: &Path,
    now_unix: i64,
) -> Vec<serde_json::Value> {
    let (enabled, tier1, tier2, scope, reset_notify) = {
        let s = crate::state::lock_or_recover(&state.settings);
        (
            s.usage_alert,
            s.usage_tier1,
            s.usage_tier2,
            s.usage_scope,
            s.usage_reset_notify,
        )
    };
    if !enabled {
        return Vec::new();
    }
    let Some(snapshot) = usage::scan_codex_quota(sessions_dir) else {
        return Vec::new();
    };
    // 告警与恢复提醒文案按当前生效语言出（第 2 波五语）。
    let lang = state.effective_language();
    let mut fired = Vec::new();
    let mut dirty = false;
    let snapshot_to_save = {
        let mut states = crate::state::lock_or_recover(&state.quota_alerts);
        for window in &snapshot.windows {
            // 盯守范围外的窗口直接跳过：不评估告警，也不往武装状态表里建条目，
            // 之后把范围放开时是干净的重新武装。
            if !usage_window_in_scope(scope, window.label) {
                continue;
            }
            let key = usage::state_key(snapshot.agent, window.label);
            let entry = states.entry(key).or_default();
            let before = entry.clone();
            // 恢复提醒判定放在武装评估之前：窗口轮换会清掉 fired 标记，
            // 评估之后就判不出旧周期是否告警过了。额度见底停手干等期间
            // 快照不更新，恢复时机按落盘的 last_resets_at 与当前时刻比。
            if reset_notify && usage::reset_notify_due(entry, now_unix) {
                entry.notified_reset = true;
                fired.push(usage::quota_reset_event_payload_lang(
                    snapshot.agent,
                    window.window_minutes,
                    window.label,
                    lang,
                ));
            }
            let remaining = usage::remaining_percent(window, now_unix);
            let maybe_tier =
                usage::evaluate_window(entry, remaining, window.resets_at, tier1, tier2);
            if *entry != before {
                dirty = true;
            }
            let Some(tier) = maybe_tier else {
                continue;
            };
            fired.push(usage::quota_event_payload_lang(
                snapshot.agent,
                window,
                tier,
                remaining,
                now_unix,
                tier1,
                tier2,
                lang,
            ));
        }
        if dirty || !fired.is_empty() {
            Some(states.clone())
        } else {
            None
        }
    };
    if let Some(states) = snapshot_to_save {
        // 已释放 quota_alerts 锁后再落盘，避免磁盘 IO 堵住其他线程。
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
    /// 语言档显式锁简中：断言里的文案与系统语言无关，任何机器跑都一致。
    fn fixture(dir: &Path) -> Arc<AppState> {
        let (audio_tx, _audio_rx) = std::sync::mpsc::channel();
        let state = AppState::new(audio_tx);
        let mut settings = Settings::default();
        settings.usage_alert = true;
        settings.ui_language = crate::settings::UiLanguage::ZhCn;
        *state.settings.lock().unwrap() = settings;
        *state.history_file.lock().unwrap() = dir.join("reminders.jsonl");
        {
            state.quota_alerts.lock().unwrap().clear();
        }
        state
    }

    #[test]
    fn poll_uses_custom_thresholds_from_settings() {
        let dir = std::env::temp_dir().join(format!("agentbell-quota-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let sessions = dir.join("sessions");
        let states_path = dir.join("quota-state.json");
        let state = fixture(&dir);
        // 自定两档 30/15：每周窗已用 75%（剩 25%）就该报第一档——
        // 默认 20 档下这个剩余不会报。
        {
            let mut settings = state.settings.lock().unwrap();
            settings.usage_tier1 = 30;
            settings.usage_tier2 = 15;
        }
        write_snapshot(&sessions, 0.0, 75.0, NOW + 48 * 3600);
        let fired = poll_quota_from(&state, &sessions, &states_path, NOW);
        assert_eq!(
            fired.len(),
            1,
            "自定 30 档下剩余 25% 应报第一档，实际 {fired:?}"
        );
        let title = fired[0]["title_hint"].as_str().unwrap();
        assert!(title.contains("不足 30%"), "{title}");
        assert!(fired[0]["message"].as_str().unwrap().contains("剩余约 25%"));
        assert!(fired[0]["message"]
            .as_str()
            .unwrap()
            .contains("约 48 小时后重置"));

        // 继续跌破第二档 15%：报第二档，标题跟自定阈值走。
        write_snapshot(&sessions, 0.0, 88.0, NOW + 48 * 3600);
        let fired2 = poll_quota_from(&state, &sessions, &states_path, NOW);
        assert_eq!(fired2.len(), 1, "剩余 12% 应报第二档，实际 {fired2:?}");
        let title2 = fired2[0]["title_hint"].as_str().unwrap();
        assert!(title2.contains("不足 15%"), "{title2}");
        // 两档状态都已落盘。
        let saved = usage::load_quota_states(&states_path);
        let weekly = saved.get("codex|7d").unwrap();
        assert!(weekly.fired_1 && weekly.fired_2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn poll_respects_window_scope_filter() {
        let dir = std::env::temp_dir().join(format!("agentbell-quota-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let sessions = dir.join("sessions");
        let states_path = dir.join("quota-state.json");
        let state = fixture(&dir);
        // 只盯每周窗：两个窗口都只剩低额度，只应发每周窗一条，主窗被关掉。
        use crate::settings::UsageWindowScope;
        state.settings.lock().unwrap().usage_scope = UsageWindowScope::Weekly;
        write_snapshot(&sessions, 88.0, 88.0, NOW + 3600);
        let fired = poll_quota_from(&state, &sessions, &states_path, NOW);
        assert_eq!(fired.len(), 1, "只盯每周窗应只发一条，实际 {fired:?}");
        assert_eq!(fired[0]["session_id"], "adhoc-quota-codex-7d");
        // 被关掉的主窗不参与武装状态：状态表里没有它的条目。
        assert!(
            !state.quota_alerts.lock().unwrap().contains_key("codex|5h"),
            "被关掉的窗口不该有武装状态条目"
        );
        let saved = usage::load_quota_states(&states_path);
        assert!(saved.contains_key("codex|7d"));
        assert!(!saved.contains_key("codex|5h"));

        // 换成只盯 5 小时窗：每周窗不再报；之前被关掉的主窗现在干净地重新武装，
        // 低额度照常报一条。
        state.settings.lock().unwrap().usage_scope = UsageWindowScope::FiveHour;
        let fired2 = poll_quota_from(&state, &sessions, &states_path, NOW + 60);
        assert_eq!(fired2.len(), 1, "换成只盯主窗应报主窗一条，实际 {fired2:?}");
        assert_eq!(fired2[0]["session_id"], "adhoc-quota-codex-5h");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 在临时会话目录里写一份带限额快照的 Codex 会话文件。
    fn write_snapshot(dir: &Path, primary_used: f64, secondary_used: f64, resets: i64) {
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
        assert!(saved.get("codex|7d").map(|s| s.fired_1).unwrap_or(false));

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
        assert_eq!(
            refired.len(),
            1,
            "窗口重置后应重新武装并再报，实际 {refired:?}"
        );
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
                fired_1: false,
                fired_2: false,
                notified_reset: false,
            },
        );
        *state.quota_alerts.lock().unwrap() = states;
        write_snapshot(&sessions, 0.0, 0.0, NOW + 3600);
        assert!(poll_quota_from(&state, &sessions, &states_path, NOW).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---------------- 额度重置恢复提醒（第 6 波 quota-reset-notify） ----------------

    /// 开着恢复提醒：本周期告警过的窗口到达记录的重置时刻后发一次
    /// 「额度已重置」通报——快照停在旧窗口（用户停手干等的真实形态）也照样
    /// 判定；发送后状态落盘，重启与再扫一轮都不重报。
    #[test]
    fn poll_sends_reset_recovery_once_after_reset_time() {
        let dir = std::env::temp_dir().join(format!("agentbell-quota-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let sessions = dir.join("sessions");
        let states_path = dir.join("quota-state.json");
        let state = fixture(&dir);
        state.settings.lock().unwrap().usage_reset_notify = true;

        // 每周窗剩 5%（直接报第二档）。write_snapshot 里每周窗的重置时刻
        // 是传入值加 500 秒（与主窗错开），即 NOW + 4100。
        write_snapshot(&sessions, 0.0, 95.0, NOW + 3600);
        let fired = poll_quota_from(&state, &sessions, &states_path, NOW);
        assert_eq!(fired.len(), 1, "先报告警一条，实际 {fired:?}");
        assert_eq!(fired[0]["session_id"], "adhoc-quota-codex-7d");

        // 推进到每周窗重置时刻之后，快照仍是旧窗口（期间没产生新快照）：
        // 应发一条恢复提醒，走标准 usage 事件入账。
        let fired = poll_quota_from(&state, &sessions, &states_path, NOW + 4200);
        assert_eq!(
            fired.len(),
            1,
            "到达重置时刻应发一条恢复提醒，实际 {fired:?}"
        );
        assert_eq!(fired[0]["event"], "usage");
        assert_eq!(fired[0]["session_id"], "adhoc-quota-reset-codex-7d");
        assert!(fired[0]["title_hint"].as_str().unwrap().contains("已重置"));
        assert!(fired[0]["message"]
            .as_str()
            .unwrap()
            .contains("可以继续使用"));
        // 恢复提醒状态已落盘，重启不重报。
        let saved = usage::load_quota_states(&states_path);
        assert!(
            saved
                .get("codex|7d")
                .map(|s| s.notified_reset)
                .unwrap_or(false),
            "恢复提醒状态应落盘"
        );

        // 再扫一轮：同周期不重发。
        let again = poll_quota_from(&state, &sessions, &states_path, NOW + 5000);
        assert!(again.is_empty(), "恢复提醒只发一次");
        // 告警与恢复提醒各留底一条。
        assert_eq!(state.history_entries().len(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 恢复提醒默认关（现状行为）：到点不发任何提醒，只在下次快照轮换后
    /// 静默重新武装；窗口从未告警过（武装状态两档全 false）时同样不发。
    #[test]
    fn poll_reset_notify_defaults_off_and_skips_unfired_windows() {
        let dir = std::env::temp_dir().join(format!("agentbell-quota-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let sessions = dir.join("sessions");
        let states_path = dir.join("quota-state.json");
        let state = fixture(&dir);
        // fixture 里 usage_reset_notify 保持默认关。

        // 告警照常；到达每周窗重置时刻（传入值 +500 秒）不发恢复提醒。
        write_snapshot(&sessions, 0.0, 95.0, NOW + 3600);
        let fired = poll_quota_from(&state, &sessions, &states_path, NOW);
        assert_eq!(fired.len(), 1, "低额度告警照常报");
        let fired = poll_quota_from(&state, &sessions, &states_path, NOW + 4200);
        assert!(fired.is_empty(), "开关关闭时不发恢复提醒，实际 {fired:?}");
        assert_eq!(state.history_entries().len(), 1);

        // 下一轮快照轮换后静默重新武装，低额度照常再报一条告警。
        write_snapshot(&sessions, 0.0, 95.0, NOW + 8 * 24 * 3600);
        let refired = poll_quota_from(&state, &sessions, &states_path, NOW + 2 * 24 * 3600);
        assert_eq!(refired.len(), 1);
        assert_eq!(refired[0]["session_id"], "adhoc-quota-codex-7d");

        // 换个视角：开关开着但窗口从未告警过（满额不触发），到点也不发恢复提醒。
        let dir2 = std::env::temp_dir().join(format!("agentbell-quota-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir2).unwrap();
        let sessions2 = dir2.join("sessions");
        let states_path2 = dir2.join("quota-state.json");
        let state2 = fixture(&dir2);
        state2.settings.lock().unwrap().usage_reset_notify = true;
        write_snapshot(&sessions2, 0.0, 0.0, NOW + 3600);
        let fired = poll_quota_from(&state2, &sessions2, &states_path2, NOW);
        assert!(fired.is_empty(), "满额窗口不报告警");
        let fired = poll_quota_from(&state2, &sessions2, &states_path2, NOW + 4200);
        assert!(
            fired.is_empty(),
            "没告警过的窗口不发恢复提醒，实际 {fired:?}"
        );
        assert!(state2.history_entries().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
    }
}
