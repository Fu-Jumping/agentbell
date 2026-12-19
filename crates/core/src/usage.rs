//! 配额用量告警（1.3 第 5 条）的数据源与判定逻辑。
//!
//! 数据源探查结论（2026-11-29，本机核实）：
//! - Codex CLI 每轮工作结束后，会把服务端返回的限额快照原样写进本机会话文件
//!   （`~/.codex/sessions/年/月/日/rollout-*.jsonl`）：`rate_limits.primary`
//!   （5 小时窗）与 `rate_limits.secondary`（每周窗）各带 `used_percent`
//!   （已用百分比）与 `resets_at`（窗口重置时刻，Unix 秒）。这是服务端口径的
//!   真实数据，只读本机文件、全程不联网。
//! - Claude Code 的本机会话记录只有逐条消息的 token 统计，没有配额百分比、
//!   窗口与重置时间，本机拿不到可靠数据，本模块不做 Claude。
//! - 竞品 mylee04/code-notify 走的是「本地 OAuth 凭证 + 官方用量接口」（需联网）；
//!   本机凭证缺失（~/.codex/auth.json 只有 API Key、~/.claude/.credentials.json
//!   不存在），且联网与 AgentBell「全本机不联网」的定位冲突，故不采用。
//!
//! 快照只在 Codex 会话活动时更新：窗口过期（resets_at 已过去）时按「已重置、
//! 剩余满额」处理，等 Codex 下次工作写入新快照再评估，绝不拿过期数字报低额度。

use chrono::TimeZone;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// 提醒事件里的新类型名：配额用量告警（普通级别通报）。
pub const EVENT_USAGE: &str = "usage";

/// 告警档位：额度剩余首次跌破第一档阈值，或首次跌破第二档阈值。
/// 两档阈值可在设置页自定（各 5–50 的整数，第二档必须低于第一档），
/// 档位本身只有先后之分：第一档先报，第二档更晚、更急。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaTier {
    First,
    Second,
}

impl QuotaTier {
    /// 卡片标题里的档位描述（带上各自当次的阈值）。
    pub fn threshold_label(self, tier1: u32, tier2: u32) -> String {
        match self {
            Self::First => format!("不足 {tier1}%"),
            Self::Second => format!("不足 {tier2}%"),
        }
    }

    /// 档位描述的三语版（第 2 波）：简中与 [`Self::threshold_label`] 逐字一致。
    pub fn threshold_label_lang(self, tier1: u32, tier2: u32, lang: crate::i18n::Lang) -> String {
        let tier = match self {
            Self::First => tier1,
            Self::Second => tier2,
        };
        crate::i18n::t(crate::i18n::Key::QuotaTierBelow, lang).replacen("{}", &format!("{tier}"), 1)
    }
}

/// 一个配额窗口的最新快照（来自 Codex 会话文件里服务端返回的数字）。
#[derive(Debug, Clone, PartialEq)]
pub struct QuotaWindow {
    /// 窗口短名："5h"（主窗）/"7d"（每周窗）。
    pub label: &'static str,
    /// 窗口长度（分钟）：300 = 5 小时，10080 = 7 天。
    pub window_minutes: u32,
    /// 服务端报的已用百分比（0–100，可为小数）。
    pub used_percent: f64,
    /// 窗口重置时刻（Unix 秒）。
    pub resets_at: i64,
}

/// 一次扫描得到的完整额度快照。
#[derive(Debug, Clone, PartialEq)]
pub struct QuotaSnapshot {
    /// 助手标识（当前只有 "codex" 有可靠本机数据源）。
    pub agent: &'static str,
    /// 有效的窗口列表（主窗与每周窗，缺失的窗口不在内）。
    pub windows: Vec<QuotaWindow>,
    /// 快照事件的时间戳（ISO 8601，取自已读到的最新一条）。
    pub observed_at: String,
}

/// 一个窗口的告警武装状态：本窗口期内两档（第一档/第二档）是否已经报过。
/// 窗口重置（resets_at 变化）后自动重新武装。`#[serde(default)]` 让旧版
/// quota-state.json（没有 notified_reset 字段）也能照常读出，缺的字段取默认。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowAlertState {
    /// 上次评估时看到的窗口重置时刻；与最新快照不同即视为新窗口。
    pub last_resets_at: i64,
    /// 剩余跌破第一档的提醒已发过。
    pub fired_1: bool,
    /// 剩余跌破第二档的提醒已发过。
    pub fired_2: bool,
    /// 「额度重置恢复提醒」（第 6 波 quota-reset-notify）：本窗口周期内已发过
    /// 恢复提醒。与两档告警标记同一落盘口径，重启不重报；窗口轮换时清零。
    pub notified_reset: bool,
}

/// 窗口剩余额度百分比（0–100）：100 减去已用并收边；
/// 窗口已过期（重置时刻已过去）按已重置处理，返回满额 100，
/// 由下一次真实快照给出新窗口的实际用量。
pub fn remaining_percent(window: &QuotaWindow, now_unix: i64) -> u32 {
    if window.resets_at <= now_unix {
        return 100;
    }
    if !window.used_percent.is_finite() {
        return 100;
    }
    (100.0 - window.used_percent).round().clamp(0.0, 100.0) as u32
}

/// 窗口有效已用百分比（0–100）：窗口已过期（重置时刻已过去）或数值非有限时归 0，
/// 与 [`remaining_percent`] 返回 100 保持一致，避免「已用 93% · 剩余 100%」的自相矛盾。
pub fn effective_used_percent(window: &QuotaWindow, now_unix: i64) -> f64 {
    if window.resets_at <= now_unix || !window.used_percent.is_finite() {
        return 0.0;
    }
    window.used_percent.clamp(0.0, 100.0)
}

/// 评估一个窗口的告警触发。同一窗口期内每档只报一次：
/// - 剩余 ≥ 第一档：不触发；
/// - 第二档 ≤ 剩余 < 第一档：首次报第一档；
/// - 剩余 < 第二档：首次报第二档（若此前第一档还没报过就一并视为已报，
///   避免一次大跌先报第一档再紧跟着报第二档连弹两条）；
/// - 快照的重置时刻与上次相差超过 5 分钟（过滤服务端时钟轻微抖动）才视为新窗口并重新武装。
///
///   两档阈值由调用方传入（这里也做防御性校验，确保第二档严格低于第一档）。
pub fn evaluate_window(
    state: &mut WindowAlertState,
    remaining: u32,
    resets_at: i64,
    tier1: u32,
    tier2: u32,
) -> Option<QuotaTier> {
    const RESET_JITTER_SECS: i64 = 300;
    let is_new_window = state.last_resets_at == 0
        || resets_at.saturating_sub(state.last_resets_at).abs() > RESET_JITTER_SECS;
    if is_new_window {
        state.last_resets_at = resets_at;
        state.fired_1 = false;
        state.fired_2 = false;
        // 恢复提醒标记与两档告警同进退：新窗口周期里旧的恢复提醒不再算数。
        state.notified_reset = false;
    }
    let effective_tier2 = if tier2 >= tier1 {
        tier1.saturating_sub(1)
    } else {
        tier2
    };
    if remaining >= tier1 {
        return None;
    }
    if remaining >= effective_tier2 {
        if !state.fired_1 {
            state.fired_1 = true;
            return Some(QuotaTier::First);
        }
        return None;
    }
    if !state.fired_2 {
        state.fired_2 = true;
        state.fired_1 = true;
        return Some(QuotaTier::Second);
    }
    None
}

/// 「额度重置恢复提醒」的触发判定（第 6 波 quota-reset-notify）：本窗口周期
/// 触发过低额度告警（任一档）、还没发过恢复提醒、且当前时刻已到达落盘记录的
/// 重置时刻。额度见底停手干等期间本机不会产生新的快照，所以恢复时机不能等
/// 快照轮换，而是拿武装状态里记录的 last_resets_at 与当前时刻直接比；
/// last_resets_at 为零（从未评估过这个窗口）不算数。调用方发送后置
/// notified_reset，本周期内不再重复发。
pub fn reset_notify_due(state: &WindowAlertState, now_unix: i64) -> bool {
    state.last_resets_at > 0
        && now_unix >= state.last_resets_at
        && !state.notified_reset
        && (state.fired_1 || state.fired_2)
}

/// 报告注 1 口径的重置倒计时档位：每周窗口六档（48/24/12/6/2/0.5 小时），
/// 更短的窗口（5 小时/每日）两档（2/0.5 小时）。取「不大于剩余时长的最大档」，
/// 只少报不多报；低于最小档如实说「不足 30 分钟」；剩余时长已为零或负数
/// （重置时刻已过去）返回「已过重置时刻」，调用方按窗口已重置处理。
pub fn reset_countdown_label(window_minutes: u32, remaining_secs: i64) -> String {
    reset_countdown_label_lang(window_minutes, remaining_secs, crate::i18n::Lang::ZhCn)
}

/// 重置倒计时档位的三语版（第 2 波）：档位判定与 [`reset_countdown_label`]
/// 完全一致，只换文案；简中逐字一致。
pub fn reset_countdown_label_lang(
    window_minutes: u32,
    remaining_secs: i64,
    lang: crate::i18n::Lang,
) -> String {
    use crate::i18n::{t, Key};
    const WEEKLY_TIERS: [f64; 6] = [48.0, 24.0, 12.0, 6.0, 2.0, 0.5];
    const SHORT_TIERS: [f64; 2] = [2.0, 0.5];
    if remaining_secs <= 0 {
        return t(Key::CountdownPastReset, lang).to_string();
    }
    let hours = remaining_secs as f64 / 3600.0;
    if hours < 0.5 {
        return t(Key::CountdownUnder30Min, lang).to_string();
    }
    let tiers: &[f64] = if window_minutes >= 7 * 24 * 60 {
        &WEEKLY_TIERS
    } else {
        &SHORT_TIERS
    };
    for tier in tiers {
        if hours >= *tier {
            return if *tier < 1.0 {
                t(Key::CountdownAbout30Min, lang).to_string()
            } else {
                crate::i18n::t1(Key::CountdownAboutHours, lang, &format_tier_hours(*tier))
            };
        }
    }
    t(Key::CountdownUnder30Min, lang).to_string()
}

/// 档位小时数的展示（去掉多余的小数点：2.0 → 2）。
fn format_tier_hours(tier: f64) -> String {
    if tier.fract() == 0.0 {
        format!("{}", tier as i64)
    } else {
        format!("{tier}")
    }
}

/// 窗口的人类称呼：7 天窗叫「每周额度」，1 天窗叫「每日额度」，
/// 其余按小时数称呼（Codex 的 5 小时主窗即「5 小时额度」）。
pub fn window_display_name(window_minutes: u32) -> String {
    window_display_name_lang(window_minutes, crate::i18n::Lang::ZhCn)
}

/// 窗口称呼的三语版（第 2 波）：简中与 [`window_display_name`] 逐字一致。
pub fn window_display_name_lang(window_minutes: u32, lang: crate::i18n::Lang) -> String {
    use crate::i18n::{t, Key};
    if window_minutes >= 7 * 24 * 60 {
        t(Key::QuotaWindowWeekly, lang).to_string()
    } else if window_minutes >= 24 * 60 {
        t(Key::QuotaWindowDaily, lang).to_string()
    } else {
        let hours = (window_minutes as f64 / 60.0).round() as i64;
        if lang == crate::i18n::Lang::Es && hours == 1 {
            "Cuota de 1 hora".to_string()
        } else {
            crate::i18n::t1(Key::QuotaWindowHours, lang, &format!("{hours}"))
        }
    }
}

/// 组装一条用量告警的标题与正文。
/// 正文按注 1 档位口径给出倒计时（如「约 48 小时后重置」），并在括号里带上
/// 精确的重置时刻（本机快照里有真实时间，如实展示）；末尾注明数据出处。
/// 窗口已过重置时刻时不拼倒计时（这种情况不会触发告警，兜住只为文案自洽）。
pub fn quota_alert_text(
    agent_display: &str,
    window: &QuotaWindow,
    tier: QuotaTier,
    remaining: u32,
    now_unix: i64,
    tier1: u32,
    tier2: u32,
) -> (String, String) {
    quota_alert_text_lang(
        agent_display,
        window,
        tier,
        remaining,
        now_unix,
        tier1,
        tier2,
        crate::i18n::Lang::ZhCn,
    )
}

/// 用量告警文案的三语版（第 2 波）：简中与 [`quota_alert_text`] 逐字一致；
/// 重置时刻括注（%m-%d %H:%M 的本地时间数字）三语共用同一格式。
#[allow(clippy::too_many_arguments)]
pub fn quota_alert_text_lang(
    agent_display: &str,
    window: &QuotaWindow,
    tier: QuotaTier,
    remaining: u32,
    now_unix: i64,
    tier1: u32,
    tier2: u32,
    lang: crate::i18n::Lang,
) -> (String, String) {
    use crate::i18n::{t, Key};
    let display_name = window_display_name_lang(window.window_minutes, lang);
    let title = format!(
        "{agent_display} {display_name}{}",
        tier.threshold_label_lang(tier1, tier2, lang)
    );
    // 词条「{窗口称呼}剩余约 {数字}%」：窗口称呼在前，与原简中句式一致。
    let mut message = crate::i18n::t2(
        Key::QuotaRemaining,
        lang,
        &display_name,
        &format!("{remaining}"),
    );
    if window.resets_at > now_unix {
        let remaining_secs = window.resets_at.saturating_sub(now_unix);
        let countdown = reset_countdown_label_lang(window.window_minutes, remaining_secs, lang);
        match lang {
            crate::i18n::Lang::En | crate::i18n::Lang::Es => {
                message.push_str(&format!(", {countdown} "));
                message.push_str(t(Key::QuotaResetSuffix, lang));
            }
            crate::i18n::Lang::Ja => {
                if remaining_secs < 1800 {
                    message.push_str("、30 分以内にリセット");
                } else {
                    message.push_str(&format!("、{countdown}{}", t(Key::QuotaResetSuffix, lang)));
                }
            }
            _ => {
                message.push_str(&format!("，{countdown}{}", t(Key::QuotaResetSuffix, lang)));
            }
        }
        if let Some(t) = chrono::Local.timestamp_opt(window.resets_at, 0).earliest() {
            message.push_str(&format!(
                "{}{}{}",
                match lang {
                    crate::i18n::Lang::En | crate::i18n::Lang::Es => " (",
                    _ => "（",
                },
                t.format("%m-%d %H:%M"),
                match lang {
                    crate::i18n::Lang::En | crate::i18n::Lang::Es => ")",
                    _ => "）",
                }
            ));
        }
    } else {
        message.push_str(t(Key::QuotaWindowResetNoData, lang));
    }
    message.push_str(&t(Key::QuotaDataSource, lang).replacen("{}", agent_display, 1));
    (title, message)
}

/// 组装一条可直接交给后台入账的提醒事件数据（与 CLI/MCP 同一份载荷形态）。
/// project 占位固定写简中「本机」：留底统一存简中原词，展示与导出时按当前
/// 语言现场翻译（见 core::i18n::translate_project）。
pub fn quota_event_payload(
    agent: &str,
    window: &QuotaWindow,
    tier: QuotaTier,
    remaining: u32,
    now_unix: i64,
    tier1: u32,
    tier2: u32,
) -> Value {
    quota_event_payload_lang(
        agent,
        window,
        tier,
        remaining,
        now_unix,
        tier1,
        tier2,
        crate::i18n::Lang::ZhCn,
    )
}

/// 配额告警事件数据的三语版（第 2 波）：title_hint 与 message 按语言出文案，
/// project 占位与 session_id 形态三语一致（留底与展示同一套口径）。
#[allow(clippy::too_many_arguments)]
pub fn quota_event_payload_lang(
    agent: &str,
    window: &QuotaWindow,
    tier: QuotaTier,
    remaining: u32,
    now_unix: i64,
    tier1: u32,
    tier2: u32,
    lang: crate::i18n::Lang,
) -> Value {
    let (title, message) = quota_alert_text_lang(
        crate::event::agent_display_name(agent),
        window,
        tier,
        remaining,
        now_unix,
        tier1,
        tier2,
        lang,
    );
    serde_json::json!({
        "v": crate::event::PROTOCOL_VERSION,
        "kind": "event",
        "id": uuid::Uuid::new_v4().to_string(),
        "source": "agentbell",
        "agent": agent,
        "event": EVENT_USAGE,
        // adhoc- 前缀让落点解析明确知道这是自造会话、不做深链跳转。
        "session_id": format!("adhoc-quota-{agent}-{}", window.label),
        "title_hint": title,
        "project": "本机",
        "message": message,
        "occurred_at": crate::util::now_iso(),
    })
}

/// 组装一条「额度已重置」的恢复提醒文案（第 6 波 quota-reset-notify）。
/// 只通知一次「可以继续干活了」；窗口此时已轮换或即将轮换，不再拼倒计时。
/// 窗口称呼本身已带「额度」二字（如「每周额度」），直接接「已重置」。
pub fn quota_reset_text(agent_display: &str, window_minutes: u32) -> (String, String) {
    quota_reset_text_lang(agent_display, window_minutes, crate::i18n::Lang::ZhCn)
}

/// 「额度已重置」文案的三语版（第 2 波）：简中与 [`quota_reset_text`] 逐字一致。
pub fn quota_reset_text_lang(
    agent_display: &str,
    window_minutes: u32,
    lang: crate::i18n::Lang,
) -> (String, String) {
    use crate::i18n::Key;
    let display = window_display_name_lang(window_minutes, lang);
    let head = format!("{agent_display} {display}");
    let title = crate::i18n::t1(Key::QuotaResetDoneTitle, lang, &head);
    let message = crate::i18n::t2(Key::QuotaResetDoneMsg, lang, &head, agent_display);
    (title, message)
}

/// 组装一条可直接交给后台入账的恢复提醒事件数据（第 6 波 quota-reset-notify）。
/// 事件类型与用量告警同为 usage（普通级别通报），会话标识带 reset 前缀与
/// 窗口短名，多个窗口同轮触发时互不合并。
pub fn quota_reset_event_payload(agent: &str, window_minutes: u32, label: &str) -> Value {
    quota_reset_event_payload_lang(agent, window_minutes, label, crate::i18n::Lang::ZhCn)
}

/// 恢复提醒事件数据的三语版（第 2 波）。
pub fn quota_reset_event_payload_lang(
    agent: &str,
    window_minutes: u32,
    label: &str,
    lang: crate::i18n::Lang,
) -> Value {
    let (title, message) = quota_reset_text_lang(
        crate::event::agent_display_name(agent),
        window_minutes,
        lang,
    );
    serde_json::json!({
        "v": crate::event::PROTOCOL_VERSION,
        "kind": "event",
        "id": uuid::Uuid::new_v4().to_string(),
        "source": "agentbell",
        "agent": agent,
        "event": EVENT_USAGE,
        // adhoc- 前缀让落点解析明确知道这是自造会话、不做深链跳转。
        "session_id": format!("adhoc-quota-reset-{agent}-{label}"),
        "title_hint": title,
        "project": "本机",
        "message": message,
        "occurred_at": crate::util::now_iso(),
    })
}

// ---------------- 告警状态的落盘 ----------------

/// 告警武装状态的落盘位置：数据目录下的 quota-state.json。
/// 落盘是为了「同一窗口期只各报一次」跨重启仍然成立——不落盘的话，
/// 每次重启后首轮扫描都会把还在低额度的窗口再报一遍。
pub fn quota_state_path() -> PathBuf {
    crate::paths::data_dir().join("quota-state.json")
}

/// 读取落盘的武装状态；文件不存在或损坏时返回空表，绝不影响启动。
pub fn load_quota_states(path: &Path) -> HashMap<String, WindowAlertState> {
    const MAX_QUOTA_STATE_BYTES: u64 = 1024 * 1024;
    let Some(raw) = crate::history_stats::read_bounded_lossy(path, MAX_QUOTA_STATE_BYTES) else {
        return HashMap::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

/// 原子落盘武装状态；写失败静默（最坏情况是重启后多报一次，不影响功能）。
pub fn save_quota_states(path: &Path, states: &HashMap<String, WindowAlertState>) {
    if let Ok(json) = serde_json::to_vec_pretty(states) {
        let _ = crate::util::atomic_write(path, &json);
    }
}

/// 武装状态表里的键：`{助手}|{窗口短名}`，如 `codex|7d`。
pub fn state_key(agent: &str, label: &str) -> String {
    format!("{agent}|{label}")
}

// ---------------- Codex 会话目录与本机扫描 ----------------

/// Codex 的会话文件目录：优先 CODEX_HOME 环境变量，其次用户主目录下的 .codex/sessions。
/// 目录不存在返回 None（没装 Codex 就没有用量告警）。
pub fn codex_sessions_dir() -> Option<PathBuf> {
    let codex_home = std::env::var_os("CODEX_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| crate::paths::home_dir().map(|home| home.join(".codex")))?;
    let dir = codex_home.join("sessions");
    dir.is_dir().then_some(dir)
}

/// 只回看最近几天的会话文件：5 小时窗一天至少轮换几轮，每周窗的过期快照
/// 本来就会按「已重置」处理，更早的文件扫了也不会改变结论，还拖慢扫描。
const RECENT_DAY_DIRS: usize = 3;

/// 扫描 Codex 会话文件，取「最近一条有效限额快照」。
/// 会话文件是逐行追加的 JSON（每行一个事件），只在含 `"rate_limits"` 的行上
/// 尝试解析；窗口字段为空（会话刚开、还没拿到限额）的行跳过。
/// 多文件并行会话时取事件时间戳最新的那份（时间戳解析不了退回文件修改时间）。
/// 快照里可能带有已过期的窗口（Codex 久未使用），是否过期由调用方拿当前时刻
/// 用 [`remaining_percent`] 判断，本函数不代劳。
pub fn scan_codex_quota(sessions_dir: &Path) -> Option<QuotaSnapshot> {
    let mut best: Option<(i64, QuotaSnapshot)> = None;
    for file in recent_rollout_files(sessions_dir) {
        let mtime_fallback_ms = file
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        if let Some((ts_ms, windows, observed_at)) =
            latest_snapshot_in_file(&file, mtime_fallback_ms)
        {
            if best
                .as_ref()
                .map(|(best_ts, _)| ts_ms > *best_ts)
                .unwrap_or(true)
            {
                best = Some((
                    ts_ms,
                    QuotaSnapshot {
                        agent: "codex",
                        windows,
                        observed_at,
                    },
                ));
            }
        }
    }
    best.map(|(_, snapshot)| snapshot)
}

/// 列出最近几天的会话文件：sessions/年/月/日/rollout-*.jsonl。
/// 年、月、日均按数值倒序遍历，累计收集满 `RECENT_DAY_DIRS` 个非空日期目录即停止，
/// 防止跨月跨年扫描上百个旧目录；每个日期目录内按修改时间倒序排列。
fn recent_rollout_files(sessions_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut collected_days = 0usize;
    let Ok(years) = std::fs::read_dir(sessions_dir) else {
        return out;
    };
    let mut year_entries: Vec<(u32, String)> = years
        .flatten()
        .filter(|e| e.file_type().map(|ft| ft.is_dir()).unwrap_or(false))
        .filter_map(|e| e.file_name().to_str().map(String::from))
        .filter(|name| name.len() == 4 && name.chars().all(|c| c.is_ascii_digit()))
        .filter_map(|name| name.parse::<u32>().ok().map(|n| (n, name)))
        .collect();
    year_entries.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));

    'outer: for (_, year) in year_entries {
        let Ok(months) = std::fs::read_dir(sessions_dir.join(&year)) else {
            continue;
        };
        let mut month_entries: Vec<(u32, String)> = months
            .flatten()
            .filter(|e| e.file_type().map(|ft| ft.is_dir()).unwrap_or(false))
            .filter_map(|e| e.file_name().to_str().map(String::from))
            .filter(|name| !name.is_empty() && name.chars().all(|c| c.is_ascii_digit()))
            .filter_map(|name| name.parse::<u32>().ok().map(|n| (n, name)))
            .collect();
        month_entries.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));

        for (_, month) in month_entries {
            let Ok(days) = std::fs::read_dir(sessions_dir.join(&year).join(&month)) else {
                continue;
            };
            let mut day_entries: Vec<(u32, String)> = days
                .flatten()
                .filter(|e| e.file_type().map(|ft| ft.is_dir()).unwrap_or(false))
                .filter_map(|e| e.file_name().to_str().map(String::from))
                .filter(|name| !name.is_empty() && name.chars().all(|c| c.is_ascii_digit()))
                .filter_map(|name| name.parse::<u32>().ok().map(|n| (n, name)))
                .collect();
            day_entries.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));

            for (_, day) in day_entries {
                let Ok(files) = std::fs::read_dir(sessions_dir.join(&year).join(&month).join(&day))
                else {
                    continue;
                };
                let mut day_files: Vec<(std::time::SystemTime, PathBuf)> = files
                    .flatten()
                    .filter_map(|entry| {
                        if !entry.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
                            return None;
                        }
                        let path = entry.path();
                        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                            return None;
                        }
                        let mtime = entry
                            .metadata()
                            .and_then(|m| m.modified())
                            .unwrap_or(std::time::UNIX_EPOCH);
                        Some((mtime, path))
                    })
                    .collect();
                if day_files.is_empty() {
                    continue;
                }
                day_files.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
                for (_, path) in day_files {
                    out.push(path);
                }
                collected_days += 1;
                if collected_days >= RECENT_DAY_DIRS {
                    break 'outer;
                }
            }
        }
    }
    out
}

/// 从单个会话文件尾部倒序读取，取「最后一条含有效窗口的限额快照」。
/// 按 64 KiB 分块逆向扫描，遇到非法 UTF-8 字节做容错转换（绝不中途放弃），
/// 找到最新有效快照即返回，避免大文件从头全量读盘。
fn latest_snapshot_in_file(
    path: &Path,
    mtime_fallback_ms: i64,
) -> Option<(i64, Vec<QuotaWindow>, String)> {
    const CHUNK_SIZE: usize = 64 * 1024;
    const MAX_LINE_BYTES: usize = 2 * 1024 * 1024;

    let mut file = std::fs::File::open(path).ok()?;
    let mut pos = file.metadata().ok()?.len();
    if pos == 0 {
        return None;
    }
    let mut carry_rev: Vec<u8> = Vec::new();
    let mut skipping_oversized = false;

    while pos > 0 {
        let read_len = (pos as usize).min(CHUNK_SIZE);
        pos -= read_len as u64;
        file.seek(SeekFrom::Start(pos)).ok()?;
        let mut chunk = vec![0u8; read_len];
        file.read_exact(&mut chunk).ok()?;

        for &byte in chunk.iter().rev() {
            if byte == b'\n' {
                if !skipping_oversized && !carry_rev.is_empty() {
                    carry_rev.reverse();
                    if let Some(found) = parse_snapshot_line(&carry_rev, mtime_fallback_ms) {
                        return Some(found);
                    }
                }
                carry_rev.clear();
                skipping_oversized = false;
            } else if !skipping_oversized {
                if carry_rev.len() >= MAX_LINE_BYTES {
                    carry_rev.clear();
                    skipping_oversized = true;
                } else {
                    carry_rev.push(byte);
                }
            }
        }
    }

    if !skipping_oversized && !carry_rev.is_empty() {
        carry_rev.reverse();
        return parse_snapshot_line(&carry_rev, mtime_fallback_ms);
    }
    None
}

fn parse_snapshot_line(
    raw_line: &[u8],
    mtime_fallback_ms: i64,
) -> Option<(i64, Vec<QuotaWindow>, String)> {
    let line = String::from_utf8_lossy(raw_line);
    if !line.contains("\"rate_limits\"") {
        return None;
    }
    let value = serde_json::from_str::<Value>(&line).ok()?;
    let windows = parse_rate_limits(&value)?;
    let (ts_ms, iso) = event_timestamp(&value, mtime_fallback_ms);
    Some((ts_ms, windows, iso))
}

/// 解析一行事件里的限额窗口：rate_limits.primary（5 小时窗）与
/// .secondary（每周窗）。两个字段都是 null 或缺数字时返回 None。
fn parse_rate_limits(value: &Value) -> Option<Vec<QuotaWindow>> {
    let limits = value.get("payload")?.get("rate_limits")?;
    let mut out = Vec::new();
    for (label, key, minutes) in [("5h", "primary", 300u32), ("7d", "secondary", 7 * 24 * 60)] {
        let Some(item) = limits.get(key) else {
            continue;
        };
        let used = item.get("used_percent").and_then(Value::as_f64);
        let resets = item.get("resets_at").and_then(Value::as_i64);
        if let (Some(used), Some(resets)) = (used, resets) {
            if !used.is_finite() {
                continue;
            }
            // 服务端偶发超 100 或负数，收边到 0–100。
            let used = used.clamp(0.0, 100.0);
            // 窗口长度以服务端字段为准，排除 0 或溢出值。
            let minutes = item
                .get("window_minutes")
                .and_then(Value::as_u64)
                .filter(|&m| m > 0)
                .map(|m| u32::try_from(m).unwrap_or(minutes))
                .unwrap_or(minutes);
            out.push(QuotaWindow {
                label,
                window_minutes: minutes,
                used_percent: used,
                resets_at: resets,
            });
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// 事件的发生时间：ISO 时间戳解析成 Unix 毫秒（保留亚秒精度用于同秒排序）；解析不了退回文件修改时间。
fn event_timestamp(value: &Value, fallback_ms: i64) -> (i64, String) {
    let raw = value
        .get("timestamp")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match chrono::DateTime::parse_from_rfc3339(raw) {
        Ok(at) => (at.timestamp_millis(), raw.to_string()),
        Err(_) => (fallback_ms, String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const NOW: i64 = 1_800_000_000; // 2027-01-15 前后的固定「当前时刻」

    /// 在临时目录写一份会话文件（每行一个 JSON 事件）。
    fn write_rollout(dir: &Path, name: &str, lines: &[String]) -> PathBuf {
        let day = dir.join("2026").join("11").join("28");
        std::fs::create_dir_all(&day).unwrap();
        let path = day.join(name);
        let mut file = std::fs::File::create(&path).unwrap();
        for line in lines {
            writeln!(file, "{line}").unwrap();
        }
        path
    }

    fn rate_limit_line(ts: &str, primary_used: f64, secondary_used: f64, resets: i64) -> String {
        format!(
            r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"limit_id":"codex","primary":{{"used_percent":{primary_used},"window_minutes":300,"resets_at":{resets}}},"secondary":{{"used_percent":{secondary_used},"window_minutes":10080,"resets_at":{}}}}}}}}}"#,
            resets + 1000
        )
    }

    fn null_rate_limit_line(ts: &str) -> String {
        format!(
            r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","rate_limits":{{"primary":null,"secondary":null}}}}}}"#
        )
    }

    fn noise_line() -> String {
        r#"{"timestamp":"2026-11-28T10:00:00.000Z","type":"event_msg","payload":{"type":"user_message"}}"#.into()
    }

    #[test]
    fn scan_picks_latest_snapshot_and_skips_null_and_noise_lines() {
        let dir = std::env::temp_dir().join(format!("agentbell-usage-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let resets = NOW + 3600;
        write_rollout(
            &dir,
            "rollout-a.jsonl",
            &[
                noise_line(),
                rate_limit_line("2026-11-28T10:00:00.000Z", 40.0, 10.0, resets),
                null_rate_limit_line("2026-11-28T10:05:00.000Z"),
                rate_limit_line("2026-11-28T10:10:00.000Z", 62.0, 12.5, resets),
                null_rate_limit_line("2026-11-28T10:15:00.000Z"),
            ],
        );

        let snapshot = scan_codex_quota(&dir).expect("应能扫到有效快照");
        assert_eq!(snapshot.agent, "codex");
        assert_eq!(snapshot.observed_at, "2026-11-28T10:10:00.000Z");
        assert_eq!(snapshot.windows.len(), 2);
        let primary = snapshot.windows.iter().find(|w| w.label == "5h").unwrap();
        assert_eq!(primary.used_percent, 62.0);
        assert_eq!(primary.window_minutes, 300);
        assert_eq!(primary.resets_at, resets);
        let weekly = snapshot.windows.iter().find(|w| w.label == "7d").unwrap();
        assert_eq!(weekly.window_minutes, 7 * 24 * 60);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_prefers_newest_file_by_event_timestamp() {
        let dir = std::env::temp_dir().join(format!("agentbell-usage-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let resets = NOW + 3600;
        // 旧文件：更早的快照。
        write_rollout(
            &dir,
            "rollout-old.jsonl",
            &[rate_limit_line(
                "2026-11-26T09:00:00.000Z",
                42.0,
                7.0,
                resets,
            )],
        );
        // 新文件：只有 null 窗口的行为主，末尾一条有效快照时间更晚。
        write_rollout(
            &dir,
            "rollout-new.jsonl",
            &[
                null_rate_limit_line("2026-11-28T12:00:00.000Z"),
                rate_limit_line("2026-11-28T12:30:00.000Z", 5.0, 90.0, resets),
            ],
        );

        let snapshot = scan_codex_quota(&dir).expect("应取时间戳最新的文件");
        assert_eq!(snapshot.windows[0].used_percent, 5.0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_returns_none_without_valid_snapshots() {
        let dir = std::env::temp_dir().join(format!("agentbell-usage-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        write_rollout(
            &dir,
            "rollout-empty.jsonl",
            &[
                noise_line(),
                null_rate_limit_line("2026-11-28T10:00:00.000Z"),
            ],
        );
        assert!(scan_codex_quota(&dir).is_none());
        assert!(scan_codex_quota(&dir.join("不存在")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_handles_non_utf8_prefix_and_caps_total_day_dirs() {
        let dir =
            std::env::temp_dir().join(format!("agentbell-usage-tail-{}", uuid::Uuid::new_v4()));
        // 制造 4 个跨月/跨年的日期目录，最旧目录里的更高时间戳不应被扫描（总量最多 3 个非空日目录）。
        for (y, m, d, ts, used) in [
            ("2026", "12", "10", "2026-12-10T10:00:00.000Z", 11.0),
            ("2026", "12", "09", "2026-12-09T10:00:00.000Z", 22.0),
            ("2026", "11", "30", "2026-11-30T10:00:00.000Z", 33.0),
            ("2025", "12", "31", "2027-01-01T10:00:00.000Z", 99.0),
        ] {
            let day = dir.join(y).join(m).join(d);
            std::fs::create_dir_all(&day).unwrap();
            let mut file = std::fs::File::create(day.join("rollout-x.jsonl")).unwrap();
            // 前面故意放非法 UTF-8 字节，尾部倒序扫描仍必须找到有效快照。
            file.write_all(b"\xff\xfe bad utf8 line\n").unwrap();
            writeln!(file, "{}", rate_limit_line(ts, used, 10.0, NOW + 3600)).unwrap();
        }
        let files = recent_rollout_files(&dir);
        assert_eq!(files.len(), RECENT_DAY_DIRS);
        let snap = scan_codex_quota(&dir).expect("should find snapshot despite bad UTF-8 prefix");
        assert_eq!(snap.windows[0].used_percent, 11.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn evaluate_window_ignores_minor_resets_at_jitter() {
        let resets = NOW + 3600;
        let mut state = fresh_state();
        assert_eq!(
            evaluate_window(&mut state, 18, resets, 20, 10),
            Some(QuotaTier::First)
        );
        // 服务端抖动 ±60 秒，不应重置已报标记。
        assert_eq!(evaluate_window(&mut state, 18, resets + 60, 20, 10), None);
        assert_eq!(evaluate_window(&mut state, 18, resets - 120, 20, 10), None);
        // 超过 5 分钟才是真正新窗口。
        assert_eq!(
            evaluate_window(&mut state, 18, resets + 600, 20, 10),
            Some(QuotaTier::First)
        );
    }

    #[test]
    fn remaining_percent_subtracts_used_and_expires_old_windows() {
        let window = QuotaWindow {
            label: "7d",
            window_minutes: 7 * 24 * 60,
            used_percent: 93.4,
            resets_at: NOW + 100,
        };
        assert_eq!(remaining_percent(&window, NOW), 7, "100-93.4 四舍五入到 7");
        // 窗口已过期：按已重置处理，视为满额。
        assert_eq!(remaining_percent(&window, NOW + 200), 100);
        // 超额与负数都收边。
        let mut over = window.clone();
        over.used_percent = 120.0;
        assert_eq!(remaining_percent(&over, NOW), 0);
        over.used_percent = -5.0;
        assert_eq!(remaining_percent(&over, NOW), 100);
    }

    // ---------------- 阈值触发与重新武装 ----------------

    fn fresh_state() -> WindowAlertState {
        WindowAlertState {
            last_resets_at: 0,
            fired_1: false,
            fired_2: false,
            notified_reset: false,
        }
    }

    #[test]
    fn thresholds_fire_once_per_window_in_order() {
        let resets = NOW + 3600;
        let mut state = fresh_state();
        // 满额不触发。
        assert_eq!(evaluate_window(&mut state, 95, resets, 20, 10), None);
        // 首次跌破 20% 报第一档；同窗口再报不了第二次。
        assert_eq!(
            evaluate_window(&mut state, 19, resets, 20, 10),
            Some(QuotaTier::First)
        );
        assert_eq!(evaluate_window(&mut state, 18, resets, 20, 10), None);
        // 继续跌破 10% 报第二档，同样只报一次。
        assert_eq!(
            evaluate_window(&mut state, 9, resets, 20, 10),
            Some(QuotaTier::Second)
        );
        assert_eq!(evaluate_window(&mut state, 3, resets, 20, 10), None);
    }

    #[test]
    fn custom_thresholds_fire_at_their_own_values() {
        let resets = NOW + 3600;
        let mut state = fresh_state();
        // 自定两档 30/15：剩余 28% 就该报第一档（默认 20 档时不会报）。
        assert_eq!(
            evaluate_window(&mut state, 28, resets, 30, 15),
            Some(QuotaTier::First)
        );
        // 两档之间只报一次。
        assert_eq!(evaluate_window(&mut state, 20, resets, 30, 15), None);
        // 跌破第二档 15% 报第二档。
        assert_eq!(
            evaluate_window(&mut state, 14, resets, 30, 15),
            Some(QuotaTier::Second)
        );
        assert_eq!(evaluate_window(&mut state, 5, resets, 30, 15), None);
    }

    #[test]
    fn one_shot_drop_fires_only_lower_tier() {
        let resets = NOW + 3600;
        let mut state = fresh_state();
        // 一次从 30% 掉到 5%：直接报更低的第二档，第一档一并视为已报，不连弹两条。
        assert_eq!(
            evaluate_window(&mut state, 5, resets, 20, 10),
            Some(QuotaTier::Second)
        );
        assert!(state.fired_1 && state.fired_2);
        assert_eq!(evaluate_window(&mut state, 4, resets, 20, 10), None);
    }

    #[test]
    fn window_reset_rearms_both_tiers() {
        let old_resets = NOW + 3600;
        let new_resets = NOW + 7 * 24 * 3600;
        let mut state = fresh_state();
        assert_eq!(
            evaluate_window(&mut state, 15, old_resets, 20, 10),
            Some(QuotaTier::First)
        );
        assert_eq!(
            evaluate_window(&mut state, 15, old_resets, 20, 10),
            None,
            "同窗口不重复报"
        );
        // 窗口重置（重置时刻变了）→ 重新武装；新窗口额度再次跌破 20% 照常报。
        assert_eq!(
            evaluate_window(&mut state, 12, new_resets, 20, 10),
            Some(QuotaTier::First)
        );
        assert_eq!(evaluate_window(&mut state, 12, new_resets, 20, 10), None);
        // 过期窗口按满额处理：不触发。
        assert_eq!(
            evaluate_window(
                &mut state,
                remaining_percent(
                    &QuotaWindow {
                        label: "5h",
                        window_minutes: 300,
                        used_percent: 99.0,
                        resets_at: new_resets,
                    },
                    NOW + 8 * 24 * 3600
                ),
                new_resets,
                20,
                10
            ),
            None
        );
    }

    #[test]
    fn window_reset_rearms_with_custom_thresholds_too() {
        let old_resets = NOW + 3600;
        let new_resets = NOW + 7 * 24 * 3600;
        let mut state = fresh_state();
        // 自定档 35/18：老窗口两档都报过后，窗口重置要全部重新武装，
        // 新窗口从两档之间再跌一次，第一档、第二档都还能照常报。
        assert_eq!(
            evaluate_window(&mut state, 30, old_resets, 35, 18),
            Some(QuotaTier::First)
        );
        assert_eq!(
            evaluate_window(&mut state, 16, old_resets, 35, 18),
            Some(QuotaTier::Second)
        );
        assert!(state.fired_1 && state.fired_2);
        // 重置后重新武装：先报第一档、再报第二档，各一次。
        assert_eq!(
            evaluate_window(&mut state, 30, new_resets, 35, 18),
            Some(QuotaTier::First)
        );
        assert_eq!(
            evaluate_window(&mut state, 30, new_resets, 35, 18),
            None,
            "第一档已报过"
        );
        assert_eq!(
            evaluate_window(&mut state, 17, new_resets, 35, 18),
            Some(QuotaTier::Second)
        );
        assert_eq!(
            evaluate_window(&mut state, 16, new_resets, 35, 18),
            None,
            "第二档已报过"
        );
    }

    #[test]
    fn rebound_above_threshold_does_not_refire() {
        let resets = NOW + 3600;
        let mut state = fresh_state();
        assert_eq!(
            evaluate_window(&mut state, 15, resets, 20, 10),
            Some(QuotaTier::First)
        );
        // 剩余回升越过阈值（理论情形）后再次跌破：同窗口期内不再报。
        assert_eq!(evaluate_window(&mut state, 60, resets, 20, 10), None);
        assert_eq!(evaluate_window(&mut state, 15, resets, 20, 10), None);
    }

    // ---------------- 额度重置恢复提醒（第 6 波 quota-reset-notify） ----------------

    #[test]
    fn reset_notify_due_needs_fired_and_elapsed_reset() {
        let mut state = fresh_state();
        // 从未评估过（重置时刻为零）：不算数，防止空状态误触发。
        assert!(!reset_notify_due(&state, NOW));
        state.last_resets_at = NOW + 100;
        // 没告警过（两档都没报）：不发。
        assert!(!reset_notify_due(&state, NOW + 200));
        state.fired_1 = true;
        // 还没到重置时刻：不发。
        assert!(!reset_notify_due(&state, NOW));
        // 到点（含之后）：判定满足，只发一次由调用方置标记保证。
        assert!(reset_notify_due(&state, NOW + 100));
        assert!(reset_notify_due(&state, NOW + 150));
        // 已通知过：不再发。
        state.notified_reset = true;
        assert!(!reset_notify_due(&state, NOW + 150));
        // 第二档告警过同样算数。
        let mut second_tier = fresh_state();
        second_tier.last_resets_at = NOW + 100;
        second_tier.fired_2 = true;
        assert!(reset_notify_due(&second_tier, NOW + 100));
    }

    #[test]
    fn window_rotation_clears_reset_notified_flag() {
        let old_resets = NOW + 3600;
        let new_resets = NOW + 7 * 24 * 3600;
        let mut state = fresh_state();
        assert_eq!(
            evaluate_window(&mut state, 15, old_resets, 20, 10),
            Some(QuotaTier::First)
        );
        state.notified_reset = true;
        // 窗口轮换：恢复提醒标记与两档告警一起重新武装。
        assert_eq!(
            evaluate_window(&mut state, 15, new_resets, 20, 10),
            Some(QuotaTier::First)
        );
        assert!(!state.notified_reset, "新窗口周期里旧的恢复提醒标记应清零");
    }

    #[test]
    fn window_alert_state_tolerates_old_disk_format() {
        // 旧版 quota-state.json 没有 notified_reset 字段：要能照常读出，取默认（未通知过）。
        let raw = r#"{"codex|7d": {"last_resets_at": 123, "fired_1": true, "fired_2": false}}"#;
        let states: HashMap<String, WindowAlertState> =
            serde_json::from_str(raw).expect("旧落盘格式应能解析");
        let saved = states.get("codex|7d").unwrap();
        assert!(saved.fired_1);
        assert!(!saved.notified_reset, "缺字段回到默认（未通知过恢复）");

        // 新格式存盘读回，字段名原样落盘。
        let mut states: HashMap<String, WindowAlertState> = HashMap::new();
        states.insert(
            state_key("codex", "5h"),
            WindowAlertState {
                last_resets_at: 7,
                fired_1: true,
                fired_2: true,
                notified_reset: true,
            },
        );
        let raw = serde_json::to_string(&states).unwrap();
        assert!(raw.contains("notified_reset"));
        let loaded: HashMap<String, WindowAlertState> = serde_json::from_str(&raw).unwrap();
        assert!(loaded.get("codex|5h").unwrap().notified_reset);
    }

    // ---------------- 重置倒计时档位（报告注 1 口径） ----------------

    #[test]
    fn weekly_window_uses_six_tiers() {
        let weekly = 7 * 24 * 60;
        let cases: [(i64, &str); 7] = [
            (100 * 3600, "约 48 小时"),
            (47 * 3600, "约 24 小时"),
            (23 * 3600, "约 12 小时"),
            (11 * 3600, "约 6 小时"),
            (5 * 3600, "约 2 小时"),
            (90 * 60, "约 30 分钟"),
            (20 * 60, "不足 30 分钟"),
        ];
        for (remaining, want) in cases {
            assert_eq!(
                reset_countdown_label(weekly, remaining),
                want,
                "剩余 {remaining} 秒"
            );
        }
    }

    #[test]
    fn short_window_uses_two_tiers() {
        let short = 300;
        assert_eq!(reset_countdown_label(short, 3 * 3600), "约 2 小时");
        assert_eq!(reset_countdown_label(short, 2 * 3600), "约 2 小时");
        assert_eq!(
            reset_countdown_label(short, 60 * 60),
            "约 30 分钟",
            "1 小时不足 2 小时档，落到 30 分钟档"
        );
        assert_eq!(reset_countdown_label(short, 10 * 60), "不足 30 分钟");
        // 过期（剩余归零或为负）如实说已过重置时刻。
        assert_eq!(reset_countdown_label(short, 0), "已过重置时刻");
        assert_eq!(reset_countdown_label(short, -60), "已过重置时刻");
    }

    #[test]
    fn window_display_name_matches_report_wording() {
        assert_eq!(window_display_name(10080), "每周额度");
        assert_eq!(window_display_name(1440), "每日额度");
        assert_eq!(window_display_name(300), "5 小时额度");
    }

    // ---------------- 配额文案三语（第 2 波） ----------------

    /// 简中档三语函数与旧函数逐字一致（现状行为即简中），
    /// 繁中/英文各出自然句式；重置时刻括注共用同一数字格式。
    #[test]
    fn quota_alert_text_has_three_language_variant() {
        use crate::i18n::Lang;
        let window = QuotaWindow {
            label: "7d",
            window_minutes: 10080,
            used_percent: 93.0,
            resets_at: NOW + 48 * 3600,
        };
        for lang in Lang::all() {
            let (title, message) =
                quota_alert_text_lang("Codex", &window, QuotaTier::First, 7, NOW, 20, 10, lang);
            let (zh_title, zh_message) =
                quota_alert_text("Codex", &window, QuotaTier::First, 7, NOW, 20, 10);
            match lang {
                Lang::ZhCn => {
                    assert_eq!(title, zh_title);
                    assert_eq!(message, zh_message);
                }
                Lang::ZhTw => {
                    assert!(title.contains("每週額度不足 20%"), "{title}");
                    assert!(message.contains("剩餘約 7%"), "{message}");
                    assert!(message.contains("約 48 小時後重置"), "{message}");
                    assert!(message.contains("資料取自 Codex"), "{message}");
                    assert!(!message.contains('简'), "繁中不得混入简体字形");
                }
                Lang::En => {
                    assert!(title.contains("Weekly quota below 20%"), "{title}");
                    assert!(message.contains("about 7% left"), "{message}");
                    assert!(message.contains("until reset"), "{message}");
                    assert!(message.contains("Codex session logs"), "{message}");
                }
                Lang::Ja => {
                    assert!(title.contains("週間クォータが 20% 未満"), "{title}");
                    assert!(message.contains("残り約 7%"), "{message}");
                    assert!(message.contains("後にリセット"), "{message}");
                    assert!(message.contains("Codex セッションログ"), "{message}");
                }
                Lang::Es => {
                    assert!(
                        title.contains("Cuota semanal por debajo del 20%"),
                        "{title}"
                    );
                    assert!(message.contains("queda aprox. 7%"), "{message}");
                    assert!(message.contains("para el reinicio"), "{message}");
                    assert!(message.contains("registros locales de Codex"), "{message}");
                }
            }
            // 三语重置时刻括注共用同一数字格式（本地时间 %m-%d %H:%M）：
            // 取各语言句尾括注里的数字串（含连字符与冒号）比对。
            let digits = |s: &str| {
                s.rsplit(['（', '('])
                    .next()
                    .unwrap_or("")
                    .chars()
                    .filter(|c| c.is_ascii_digit() || *c == '-')
                    .collect::<String>()
            };
            let (_, zh_message) =
                quota_alert_text("Codex", &window, QuotaTier::First, 7, NOW, 20, 10);
            let (_, other) =
                quota_alert_text_lang("Codex", &window, QuotaTier::First, 7, NOW, 20, 10, lang);
            assert_eq!(
                digits(&zh_message),
                digits(&other),
                "重置时刻的数字部分三语应一致"
            );
        }
    }

    /// 额度已重置文案与恢复事件载荷三语：简中逐字一致，繁中英文完整成句；
    /// project 占位三语都写简中「本机」（留底统一存简中原词，展示现场翻译）。
    #[test]
    fn quota_reset_text_has_three_language_variant() {
        use crate::i18n::Lang;
        for lang in Lang::all() {
            let (title, message) = quota_reset_text_lang("Codex", 10080, lang);
            match lang {
                Lang::ZhCn => {
                    assert_eq!(title, "Codex 每周额度已重置");
                    assert_eq!(
                        message,
                        "Codex 每周额度已重置回满，可以继续使用了。数据取自 Codex 写在本机的会话记录，仅供参考。"
                    );
                }
                Lang::ZhTw => {
                    assert_eq!(title, "Codex 每週額度已重置");
                    assert!(message.contains("已重置回滿，可以繼續使用了"), "{message}");
                }
                Lang::En => {
                    assert_eq!(title, "Codex Weekly quota has been reset");
                    assert!(message.contains("has been refilled"), "{message}");
                }
                Lang::Ja => {
                    assert_eq!(title, "Codex 週間クォータがリセットされました");
                    assert!(message.contains("が回復し、再び利用できます"), "{message}");
                }
                Lang::Es => {
                    assert_eq!(title, "Codex Cuota semanal se ha reiniciado");
                    assert!(
                        message.contains("se ha restablecido y ya está disponible"),
                        "{message}"
                    );
                }
            }
            let payload = quota_reset_event_payload_lang("codex", 10080, "7d", lang);
            assert_eq!(payload["project"], "本机");
            assert_eq!(payload["session_id"], "adhoc-quota-reset-codex-7d");
        }
    }

    /// 窗口称呼与倒计时档位三语：档位判定与简中版完全一致，只换文案。
    #[test]
    fn window_name_and_countdown_have_three_language_variant() {
        use crate::i18n::Lang;
        assert_eq!(window_display_name_lang(10080, Lang::ZhTw), "每週額度");
        assert_eq!(window_display_name_lang(1440, Lang::En), "Daily quota");
        assert_eq!(window_display_name_lang(300, Lang::En), "5-hour quota");
        assert_eq!(window_display_name_lang(300, Lang::ZhTw), "5 小時額度");
        assert_eq!(
            reset_countdown_label_lang(10080, 48 * 3600, Lang::ZhTw),
            "約 48 小時"
        );
        assert_eq!(
            reset_countdown_label_lang(10080, 90 * 60, Lang::En),
            "about 30 minutes"
        );
        assert_eq!(
            reset_countdown_label_lang(10080, -1, Lang::En),
            "past reset time"
        );
        assert_eq!(window_display_name_lang(10080, Lang::Ja), "週間クォータ");
        assert_eq!(window_display_name_lang(300, Lang::Ja), "5 時間クォータ");
        assert_eq!(window_display_name_lang(1440, Lang::Es), "Cuota diaria");
        assert_eq!(window_display_name_lang(300, Lang::Es), "Cuota de 5 horas");
        assert_eq!(
            reset_countdown_label_lang(10080, 48 * 3600, Lang::Ja),
            "約 48 時間"
        );
        assert_eq!(
            reset_countdown_label_lang(10080, 90 * 60, Lang::Es),
            "aprox. 30 minutos"
        );
        // 简中档与旧函数逐字一致。
        for mins in [300, 1440, 10080] {
            for remaining in [48 * 3600, 90 * 60, -1] {
                assert_eq!(
                    reset_countdown_label_lang(mins, remaining, Lang::ZhCn),
                    reset_countdown_label(mins, remaining)
                );
            }
        }
    }

    // ---------------- 告警文案与事件载荷 ----------------

    #[test]
    fn quota_alert_text_carries_tier_countdown_and_source() {
        let window = QuotaWindow {
            label: "7d",
            window_minutes: 10080,
            used_percent: 93.0,
            resets_at: NOW + 48 * 3600,
        };
        let (title, message) = quota_alert_text("Codex", &window, QuotaTier::First, 7, NOW, 20, 10);
        assert_eq!(title, "Codex 每周额度不足 20%");
        assert!(message.contains("剩余约 7%"), "{message}");
        assert!(message.contains("约 48 小时后重置"), "{message}");
        assert!(message.contains("数据取自 Codex"), "{message}");
        let (title, _) = quota_alert_text("Codex", &window, QuotaTier::Second, 7, NOW, 20, 10);
        assert_eq!(title, "Codex 每周额度不足 10%");
        // 自定两档：标题里的阈值跟着当次的设置走。
        let (title, _) = quota_alert_text("Codex", &window, QuotaTier::First, 7, NOW, 30, 15);
        assert_eq!(title, "Codex 每周额度不足 30%");
        let (title, _) = quota_alert_text("Codex", &window, QuotaTier::Second, 7, NOW, 30, 15);
        assert_eq!(title, "Codex 每周额度不足 15%");
    }

    #[test]
    fn quota_event_payload_is_a_standard_event() {
        let window = QuotaWindow {
            label: "5h",
            window_minutes: 300,
            used_percent: 85.0,
            resets_at: NOW + 3600,
        };
        let payload = quota_event_payload("codex", &window, QuotaTier::First, 15, NOW, 20, 10);
        assert_eq!(payload["event"], "usage");
        assert_eq!(payload["agent"], "codex");
        assert_eq!(payload["source"], "agentbell");
        assert_eq!(payload["project"], "本机");
        let session = payload["session_id"].as_str().unwrap();
        assert!(session.starts_with("adhoc-quota-codex-5h"), "{session}");
        assert_eq!(agentbell_level_for_usage(), 1);
    }

    /// 恢复提醒（第 6 波 quota-reset-notify）：文案报「已重置、可以继续使用」，
    /// 载荷与告警同为 usage 事件、会话标识带 reset 前缀与窗口短名。
    #[test]
    fn quota_reset_payload_is_a_standard_usage_event() {
        let payload = quota_reset_event_payload("codex", 10080, "7d");
        assert_eq!(payload["event"], "usage");
        assert_eq!(payload["agent"], "codex");
        assert_eq!(payload["project"], "本机");
        let session = payload["session_id"].as_str().unwrap();
        assert_eq!(session, "adhoc-quota-reset-codex-7d", "{session}");
        assert_eq!(
            payload["title_hint"].as_str().unwrap(),
            "Codex 每周额度已重置"
        );
        let message = payload["message"].as_str().unwrap();
        assert!(message.contains("可以继续使用"), "{message}");
        assert!(message.contains("数据取自 Codex"), "{message}");
        // 5 小时窗的窗口称呼跟着窗口分钟数走。
        let payload = quota_reset_event_payload("codex", 300, "5h");
        assert_eq!(
            payload["title_hint"].as_str().unwrap(),
            "Codex 5 小时额度已重置"
        );
        assert_eq!(
            payload["session_id"].as_str().unwrap(),
            "adhoc-quota-reset-codex-5h"
        );
    }

    fn agentbell_level_for_usage() -> u8 {
        crate::event::level_for(crate::usage::EVENT_USAGE)
    }

    // ---------------- 武装状态的落盘 ----------------

    #[test]
    fn quota_states_roundtrip_through_disk() {
        let dir = std::env::temp_dir().join(format!("agentbell-usage-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("quota-state.json");
        let mut states: HashMap<String, WindowAlertState> = HashMap::new();
        states.insert(
            state_key("codex", "7d"),
            WindowAlertState {
                last_resets_at: 123,
                fired_1: true,
                fired_2: false,
                notified_reset: false,
            },
        );
        save_quota_states(&path, &states);
        let loaded = load_quota_states(&path);
        assert_eq!(loaded.get("codex|7d"), states.get("codex|7d"));
        // 文件缺失 / 损坏 → 空表。
        assert!(load_quota_states(&dir.join("没有.json")).is_empty());
        std::fs::write(&path, "不是 JSON").unwrap();
        assert!(load_quota_states(&path).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn effective_used_percent_matches_remaining_on_expired_and_non_finite() {
        let active = QuotaWindow {
            label: "5h",
            window_minutes: 300,
            used_percent: 120.0,
            resets_at: NOW + 60,
        };
        assert_eq!(effective_used_percent(&active, NOW), 100.0);

        let negative = QuotaWindow {
            label: "5h",
            window_minutes: 300,
            used_percent: -5.0,
            resets_at: NOW + 60,
        };
        assert_eq!(effective_used_percent(&negative, NOW), 0.0);

        let expired = QuotaWindow {
            label: "7d",
            window_minutes: 10080,
            used_percent: 93.0,
            resets_at: NOW,
        };
        assert_eq!(effective_used_percent(&expired, NOW), 0.0);
        assert_eq!(remaining_percent(&expired, NOW), 100);

        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let w = QuotaWindow {
                label: "5h",
                window_minutes: 300,
                used_percent: bad,
                resets_at: NOW + 60,
            };
            assert_eq!(effective_used_percent(&w, NOW), 0.0);
        }
    }

    #[test]
    fn load_quota_states_rejects_oversized_file() {
        let dir =
            std::env::temp_dir().join(format!("agentbell-usage-big-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("quota-state.json");
        let big = format!(r#"{{"pad":"{}"}}"#, "x".repeat(1024 * 1024 + 64));
        std::fs::write(&path, big).unwrap();
        assert!(load_quota_states(&path).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
