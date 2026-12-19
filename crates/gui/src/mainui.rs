//! 主界面（三区工作台）的后台数据与操作接口。
//!
//! 概览 / 列表 / 设置三个一级视图需要的数据与操作都从这里取：待处理清单、
//! 历史筛选、助手与项目汇总、Codex 用量快照，以及确认、跳回对话、看最后一条、
//! 静音、会议模式这些操作。读硬盘的部分（历史全量、助手项目汇总、额度扫描）
//! 全部放后台工作线程，不卡界面线程；确认与跳回走「主界面来源」的新路
//! （[`crate::state::UiSource::Main`]），绝不弹出或关闭右下角角落的小卡片。
//! 历史留底路径一律走 state.history_file，自动检查指到临时文件即可隔离。

use crate::state::{AppState, Reminder, UiSource};
use chrono::TimeZone;
use serde_json::{json, Value};
use std::sync::Arc;

/// 主界面列表里一条提醒的统一字段（待处理与历史两个页签同形）：编号、助手
/// 标识与显示名、事件类型与轻重级别、标题与正文、项目名与目录、会话标识、
/// 发生时间、重复次数，以及能否跳回对话（落点非空即可跳）。
/// 传入的展示副本已按当前语言现场翻译（见 [`crate::win::localized_display`]）：
/// 事件标签、占位助手名与占位项目名换新，真实目录名、品牌名与外部原文原样。
fn row(reminder: &Reminder) -> Value {
    json!({
        "id": reminder.id,
        "agent": reminder.agent,
        "agent_name": reminder.agent_name,
        "event": reminder.event,
        "event_label": reminder.event_label,
        "level": reminder.level,
        "title": reminder.title,
        "message": reminder.message,
        "project": reminder.project,
        "cwd": reminder.cwd,
        "session_id": reminder.session_id,
        "occurred_at": reminder.occurred_at,
        "duplicates": reminder.duplicates,
        "can_open": !reminder.handoff.is_empty(),
    })
}

/// 列表行的展示副本：按当前生效语言现场翻译（第 2 波三语），与角落卡片
/// 历史回看、CSV 导出同一套出口翻译；确认与跳回按 id 定位原始数据，不受
/// 展示翻译影响。
fn localized_row(state: &AppState, reminder: &Reminder) -> Value {
    row(&crate::win::localized_display(
        reminder,
        state.effective_language(),
    ))
}

// ---------------- 列表 · 待处理 ----------------

fn format_wake_clock(iso: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(iso)
        .map(|dt| dt.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

/// main_pending 的实质逻辑：返回整份展示清单（按当前语言现场翻译）、已延后清单与当前的
/// 防窥档。防窥开着时页面把项目名与正文替换成占位（列表顶部的「临时显示」
/// 开关归页面管，本次运行内有效），原始数据不动，确认与跳回照常按编号定位。
pub fn main_pending_inner(state: &AppState) -> Value {
    let privacy = crate::state::lock_or_recover(&state.settings).privacy_hide_details;
    let snoozed: Vec<Value> = state
        .snoozed_items()
        .into_iter()
        .map(|(r, wake_at)| {
            let mut item = localized_row(state, &r);
            if let Some(obj) = item.as_object_mut() {
                obj.insert("wake_at_display".into(), json!(format_wake_clock(&wake_at)));
                obj.insert("wake_at".into(), json!(wake_at));
            }
            item
        })
        .collect();
    json!({
        "items": state
            .pending_items()
            .iter()
            .map(|r| localized_row(state, r))
            .collect::<Vec<_>>(),
        "snoozed": snoozed,
        "privacy": privacy,
    })
}

/// 主界面待处理清单（列表 · 待处理页签）。
#[tauri::command]
pub fn main_pending(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<Value, String> {
    crate::win::require_settings_window(&window)?;
    Ok(main_pending_inner(state.inner().as_ref()))
}

pub fn main_snooze_inner(state: &AppState, id: &str, minutes: u64) -> Value {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return json!({
            "ok": false,
            "pending": state.pending(),
            "snoozed": state.snoozed_count(),
        });
    }
    match state.snooze_reminder_for(Some(trimmed), minutes, UiSource::Main) {
        Some((snoozed_id, mins, wake_at)) => json!({
            "ok": true,
            "snoozed_id": snoozed_id,
            "minutes": mins,
            "wake_at": wake_at,
            "wake_at_display": format_wake_clock(&wake_at),
            "pending": state.pending(),
            "snoozed": state.snoozed_count(),
        }),
        None => json!({
            "ok": false,
            "pending": state.pending(),
            "snoozed": state.snoozed_count(),
        }),
    }
}

#[tauri::command]
pub fn main_snooze(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    id: String,
    minutes: Option<u64>,
) -> Result<Value, String> {
    crate::win::require_settings_window(&window)?;
    Ok(main_snooze_inner(
        state.inner().as_ref(),
        &id,
        minutes.unwrap_or(5),
    ))
}

pub fn main_wake_snoozed_inner(state: &AppState, id: Option<&str>) -> Value {
    let woken = state.wake_snoozed_by_id(id, UiSource::Main);
    json!({
        "ok": !woken.is_empty(),
        "woken": woken.len(),
        "woken_ids": woken,
        "pending": state.pending(),
        "snoozed": state.snoozed_count(),
    })
}

#[tauri::command]
pub fn main_wake_snoozed(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    id: Option<String>,
) -> Result<Value, String> {
    crate::win::require_settings_window(&window)?;
    Ok(main_wake_snoozed_inner(
        state.inner().as_ref(),
        id.as_deref(),
    ))
}

// ---------------- 列表 · 历史记录 ----------------

/// 历史筛选与分页（纯逻辑，测试覆盖）：条目按「最新的在前」排序后逐条件过滤，
/// 返回（当前页条目, 满足条件的总数）。关键词不区分大小写，命中标题、说明与
/// 项目名；助手按标识精确匹配；项目按归一化目录写法比对（同一目录的不同
/// 写法算同一个）；级别 0 视为不过滤；偏移超出总数时返回空页；条数至少 1。
pub fn filter_history_page(
    entries: Vec<Reminder>,
    agent: Option<&str>,
    project: Option<&str>,
    level: Option<u8>,
    keyword: Option<&str>,
    offset: u32,
    limit: u32,
) -> (Vec<Reminder>, usize) {
    let mut items = entries;
    // 文件写入序是旧→新，回看习惯最新的在前。
    items.reverse();
    let agent = agent.map(str::trim).filter(|a| !a.is_empty());
    let want_cwd = project
        .map(crate::settings::normalize_dir_path)
        .filter(|p| !p.is_empty());
    let needle = keyword
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(str::to_lowercase);
    let level = level.filter(|l| *l > 0);
    items.retain(|r| {
        if let Some(agent) = agent {
            if !r.agent.trim().eq_ignore_ascii_case(agent) {
                return false;
            }
        }
        if let Some(level) = level {
            if r.level != level {
                return false;
            }
        }
        if let Some(cwd) = &want_cwd {
            if crate::settings::normalize_dir_path(&r.cwd) != *cwd {
                return false;
            }
        }
        if let Some(needle) = &needle {
            let haystack = format!("{}\n{}\n{}", r.title, r.message, r.project).to_lowercase();
            if !haystack.contains(needle) {
                return false;
            }
        }
        true
    });
    let total = items.len();
    let start = (offset as usize).min(total);
    let end = start.saturating_add(limit.max(1) as usize).min(total);
    (items[start..end].to_vec(), total)
}

/// 列表页历史页签「加载更多」的推进判定（纯逻辑，测试覆盖）：已取到
/// offset + shown 条时，还有剩余就给出下一次请求的偏移，取完返回空；
/// 本页条数为 0 也返回空——起始位置还小于总数时不再推进，避免按同一个
/// 起始位置原地反复空取。
/// 页面按同一口径显隐「加载更多」按钮（已取条数仍小于满足条件的总数、且
/// 上一页不是空页），两边一致才不会出现「按钮还能点、偏移却越过总数」
/// 或「还有余量却提前收起按钮」的错位。
pub fn history_more_offset(offset: u32, shown: usize, total: usize) -> Option<u32> {
    if shown == 0 {
        return None;
    }
    let next = (offset as usize).saturating_add(shown);
    if next >= total {
        None
    } else {
        Some(next as u32)
    }
}

/// main_history 的实质逻辑：按条件读盘、过滤、分页。读盘放后台工作线程；
/// 历史路径走 state.history_file（测试指到临时文件即可隔离）。
pub async fn main_history_inner(
    state: &AppState,
    agent: Option<String>,
    project: Option<String>,
    level: Option<u8>,
    keyword: Option<String>,
    offset: Option<u32>,
    limit: Option<u32>,
) -> Value {
    let path = crate::state::lock_or_recover(&state.history_file).clone();
    let offset = offset.unwrap_or(0);
    let limit = limit.unwrap_or(50).clamp(1, 200);
    let entries = tauri::async_runtime::spawn_blocking(move || crate::history::all_entries(&path))
        .await
        .unwrap_or_default();
    let (items, total) = filter_history_page(
        entries,
        agent.as_deref(),
        project.as_deref(),
        level,
        keyword.as_deref(),
        offset,
        limit,
    );
    json!({
        // 历史行同样按当前语言现场翻译（第 2 波三语），与角落历史回看、
        // CSV 导出同一套出口翻译。
        "items": items
            .iter()
            .map(|r| localized_row(state, r))
            .collect::<Vec<_>>(),
        "total": total,
        "offset": offset,
        "limit": limit,
        // 「加载更多」的收尾判定由后台按统一口径给出（见 history_more_offset），
        // 页面照显隐按钮，不再各自复刻一套偏移推进规矩。
        "has_more": history_more_offset(offset, items.len(), total).is_some(),
    })
}

/// 主界面历史记录（列表 · 历史记录页签）：按助手、项目、轻重级别、关键词
/// 过滤并分页，返回当前页条目与满足条件的总数。带引用参数的异步命令按
/// 界面框架要求包一层 Result。
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn main_history(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    agent: Option<String>,
    project: Option<String>,
    level: Option<u8>,
    keyword: Option<String>,
    offset: Option<u32>,
    limit: Option<u32>,
) -> Result<Value, String> {
    crate::win::require_settings_window(&window)?;
    Ok(main_history_inner(
        state.inner().as_ref(),
        agent,
        project,
        level,
        keyword,
        offset,
        limit,
    )
    .await)
}

// ---------------- 列表 · 按助手与项目 ----------------

/// 取较新的发生时间（纯逻辑）：两边都能解析成时刻时取靠后的那个；只有一边
/// 能解析时取能解析的那边；都解析不了返回后者（宁可用手工给的原始值也不丢
/// 字段）。用于把历史留底与当前待处理两条来源的「最近提醒时间」合到一起。
fn newest_occurred(a: &str, b: &str) -> String {
    match (
        chrono::DateTime::parse_from_rfc3339(a),
        chrono::DateTime::parse_from_rfc3339(b),
    ) {
        (Ok(x), Ok(y)) => {
            if y > x {
                b.to_string()
            } else {
                a.to_string()
            }
        }
        (Ok(_), Err(_)) => a.to_string(),
        (Err(_), _) => b.to_string(),
    }
}

/// 助手与项目汇总（纯逻辑，测试覆盖）：从历史留底（最新的在前）与当前待处理
/// 清单算出每个助手、每个项目的待处理条数、是否被屏蔽、最近提醒时间与最近
/// 若干条历史。清单是两条来源并起来的——用户清空历史后还挂着待处理的助手
/// 与项目也要留在列表里（与「待处理」页签对得上），最近提醒时间同样从待
/// 处理条目补齐。助手行按已知名单顺序排列（并入仍被屏蔽、但两条来源里都
/// 不见的助手，与设置页「接入过的助手」同一口径）；项目行按首次出现顺序，
/// 再并入清单里仍被屏蔽、但两条来源里都不见的目录。
pub fn summarize_agents_projects_lang(
    latest_first: Vec<Reminder>,
    pending: Vec<Reminder>,
    muted_agents: &[String],
    muted_projects: &[String],
    recent_per_agent: usize,
    lang: agentbell_core::i18n::Lang,
) -> Value {
    use std::collections::HashMap;
    // 单遍建索引：避免 O(项目数 × 历史条数) 反复扫描与反复归一化。
    let mut agent_hist: HashMap<String, Vec<&Reminder>> = HashMap::new();
    let mut agent_pend: HashMap<String, Vec<&Reminder>> = HashMap::new();
    let mut cwd_hist: HashMap<String, Vec<&Reminder>> = HashMap::new();
    let mut cwd_pend: HashMap<String, Vec<&Reminder>> = HashMap::new();
    let mut cwds: Vec<String> = Vec::new();
    let mut cwd_norms: Vec<String> = Vec::new();
    let mut seen_cwd: HashMap<String, ()> = HashMap::new();

    let mut record_cwd = |raw: &str| {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        let norm = crate::settings::normalize_dir_path(trimmed);
        if !norm.is_empty() && seen_cwd.insert(norm.clone(), ()).is_none() {
            cwd_norms.push(norm);
            cwds.push(trimmed.to_string());
        }
    };

    for r in &latest_first {
        agent_hist
            .entry(r.agent.trim().to_ascii_lowercase())
            .or_default()
            .push(r);
        let norm = crate::settings::normalize_dir_path(&r.cwd);
        if !norm.is_empty() {
            record_cwd(&r.cwd);
            cwd_hist.entry(norm).or_default().push(r);
        }
    }
    for r in &pending {
        agent_pend
            .entry(r.agent.trim().to_ascii_lowercase())
            .or_default()
            .push(r);
        let norm = crate::settings::normalize_dir_path(&r.cwd);
        if !norm.is_empty() {
            record_cwd(&r.cwd);
            cwd_pend.entry(norm).or_default().push(r);
        }
    }
    for cwd in muted_projects {
        record_cwd(cwd);
    }

    let mut evidence = Vec::with_capacity(latest_first.len() + pending.len());
    evidence.extend(latest_first.iter().cloned());
    evidence.extend(pending.iter().cloned());

    let seen = crate::history::agents_seen_in(&evidence);
    let agent_ids = crate::settings::merge_known_agents(seen, muted_agents.to_vec());
    let agents: Vec<Value> = agent_ids
        .iter()
        .map(|id| {
            let hit = agent_hist
                .get(id.as_str())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let pend = agent_pend
                .get(id.as_str())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let muted = muted_agents
                .iter()
                .any(|m| m.trim().eq_ignore_ascii_case(id));
            let last_at = hit
                .iter()
                .chain(pend.iter())
                .map(|r| r.occurred_at.as_str())
                .fold(String::new(), |acc, at| newest_occurred(&acc, at));
            let recent: Vec<Value> = hit
                .iter()
                .take(recent_per_agent)
                .map(|r| row(&crate::win::localized_display(r, lang)))
                .collect();
            json!({
                "id": id,
                "name": agentbell_core::i18n::translate_agent_name(
                    lang,
                    agentbell_core::event::agent_display_name(id),
                ),
                "pending": pend.len(),
                "muted": muted,
                "last_at": last_at,
                "recent": recent,
            })
        })
        .collect();

    let muted_cwd_set: std::collections::HashSet<String> = muted_projects
        .iter()
        .map(|m| crate::settings::normalize_dir_path(m))
        .collect();
    let projects: Vec<Value> = cwds
        .iter()
        .zip(cwd_norms.iter())
        .map(|(cwd, norm)| {
            let hit = cwd_hist.get(norm).map(Vec::as_slice).unwrap_or(&[]);
            let pend = cwd_pend.get(norm).map(Vec::as_slice).unwrap_or(&[]);
            let muted = muted_cwd_set.contains(norm);
            let last_at = hit
                .iter()
                .chain(pend.iter())
                .map(|r| r.occurred_at.as_str())
                .fold(String::new(), |acc, at| newest_occurred(&acc, at));
            let recent: Vec<Value> = hit
                .iter()
                .take(recent_per_agent)
                .map(|r| row(&crate::win::localized_display(r, lang)))
                .collect();
            json!({
                "cwd": cwd,
                "name": agentbell_core::util::project_name(cwd),
                "pending": pend.len(),
                "muted": muted,
                "last_at": last_at,
                "recent": recent,
            })
        })
        .collect();

    json!({ "agents": agents, "projects": projects })
}

#[cfg(test)]
pub fn summarize_agents_projects(
    latest_first: Vec<Reminder>,
    pending: Vec<Reminder>,
    muted_agents: &[String],
    muted_projects: &[String],
    recent_per_agent: usize,
) -> Value {
    summarize_agents_projects_lang(
        latest_first,
        pending,
        muted_agents,
        muted_projects,
        recent_per_agent,
        agentbell_core::i18n::Lang::ZhCn,
    )
}

/// main_agents_projects 的实质逻辑：全量留底读出来翻成最新的在前再汇总。
/// 读盘放后台工作线程；历史路径走 state.history_file（测试可隔离）。
pub async fn main_agents_projects_inner(state: &AppState) -> Value {
    let path = crate::state::lock_or_recover(&state.history_file).clone();
    let pending = state.pending_items();
    let (muted_agents, muted_projects, lang) = {
        let s = crate::state::lock_or_recover(&state.settings);
        (
            s.muted_agents.clone(),
            s.muted_projects.clone(),
            s.ui_language.resolve(crate::lang::system_lang()),
        )
    };
    let mut latest =
        tauri::async_runtime::spawn_blocking(move || crate::history::all_entries(&path))
            .await
            .unwrap_or_default();
    latest.reverse();
    summarize_agents_projects_lang(latest, pending, &muted_agents, &muted_projects, 5, lang)
}

/// 主界面助手与项目汇总（列表 · 按助手与项目页签）。
#[tauri::command]
pub async fn main_agents_projects(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<Value, String> {
    crate::win::require_settings_window(&window)?;
    Ok(main_agents_projects_inner(state.inner().as_ref()).await)
}

// ---------------- 概览 · Codex 用量快照 ----------------

/// 额度快照不可用时的空态（纯逻辑，测试覆盖）：supported 看本机有没有 Codex
/// 会话目录，available 恒为否，note 按情况给一句大白话说明——界面据此显示
/// 空态而不是报错。第 2 波：说明按当前语言出（三语）。
pub fn quota_unavailable(supported: bool, lang: agentbell_core::i18n::Lang) -> Value {
    use agentbell_core::i18n::{t, Key};
    json!({
        "supported": supported,
        "available": false,
        "note": if supported {
            t(Key::QuotaNoSnapshot, lang)
        } else {
            t(Key::QuotaNoCodex, lang)
        },
        "windows": [],
    })
}

/// 概览里一个额度窗口的展示口径（纯逻辑，测试覆盖）：返回（已用百分比,
/// 剩余百分比, 第一档已告警, 第二档已告警）。两条防自相矛盾的规矩：
/// - 窗口已过重置时刻：按「已重置、等新数据」处理——已用归 0、剩余满额、
///   上一轮触发过的两档告警标记清否（剩余满额与旧已用并存就是自相矛盾的画面）；
/// - 未过期但落盘的告警状态还停在上一个重置周期（last_resets_at 与快照的
///   重置时刻不同，后台轮询还没跑到）：旧周期的告警标记同样不作数。
pub fn quota_window_display(
    used_percent: f64,
    remaining_percent: u32,
    resets_at: i64,
    now_unix: i64,
    last_resets_at: i64,
    fired_1: bool,
    fired_2: bool,
) -> (f64, u32, bool, bool) {
    if resets_at <= now_unix {
        return (0.0, 100, false, false);
    }
    if last_resets_at != resets_at {
        return (used_percent, remaining_percent, false, false);
    }
    (used_percent, remaining_percent, fired_1, fired_2)
}

/// 一个额度窗口在概览里的行（纯逻辑，测试覆盖）：已用 / 剩余百分比、重置时刻
/// （原始秒数与本地时间）与两档告警的已报状态。
#[allow(clippy::too_many_arguments)]
pub fn quota_window_row(
    label: &str,
    display: &str,
    used_percent: f64,
    remaining_percent: u32,
    resets_at: i64,
    resets_at_iso: &str,
    alerted_tier1: bool,
    alerted_tier2: bool,
) -> Value {
    json!({
        "label": label,
        "display": display,
        "used_percent": used_percent,
        "remaining_percent": remaining_percent,
        "resets_at": resets_at,
        "resets_at_iso": resets_at_iso,
        "alerted_tier1": alerted_tier1,
        "alerted_tier2": alerted_tier2,
    })
}

type QuotaCacheEntry = (
    std::time::Instant,
    bool,
    Option<agentbell_core::usage::QuotaSnapshot>,
);

/// main_quota 的实质逻辑：本机 Codex 用量快照（概览）。扫描放后台工作线程；
/// 没有会话目录或扫不到有效快照时如实返回说明字段，不编数字。
pub async fn main_quota_inner(state: &AppState) -> Value {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<QuotaCacheEntry>>> =
        std::sync::OnceLock::new();
    const TTL: std::time::Duration = std::time::Duration::from_secs(5);

    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(None));
    let cached = crate::state::lock_or_recover(cache)
        .as_ref()
        .filter(|(at, _, _)| at.elapsed() < TTL)
        .map(|(_, supported, snap)| (*supported, snap.clone()));

    let (supported, snapshot) = match cached {
        Some(pair) => pair,
        None => {
            let dir = agentbell_core::usage::codex_sessions_dir();
            let supported = dir.is_some();
            let snap = match dir {
                Some(dir) => tauri::async_runtime::spawn_blocking(move || {
                    agentbell_core::usage::scan_codex_quota(&dir)
                })
                .await
                .unwrap_or(None),
                None => None,
            };
            *crate::state::lock_or_recover(cache) =
                Some((std::time::Instant::now(), supported, snap.clone()));
            (supported, snap)
        }
    };
    let Some(snapshot) = snapshot else {
        return quota_unavailable(supported, state.effective_language());
    };
    let lang = state.effective_language();
    let states = crate::state::lock_or_recover(&state.quota_alerts).clone();
    let now = chrono::Utc::now().timestamp();
    let windows: Vec<Value> = snapshot
        .windows
        .iter()
        .map(|w| {
            let alert = states.get(&agentbell_core::usage::state_key(snapshot.agent, w.label));
            let (last_resets_at, fired_1, fired_2) = alert
                .map(|s| (s.last_resets_at, s.fired_1, s.fired_2))
                .unwrap_or((0, false, false));
            // 展示口径防自相矛盾：过期窗口已用归 0，换窗未评估时旧告警标记清否。
            let (used, remaining, alerted_1, alerted_2) = quota_window_display(
                w.used_percent,
                agentbell_core::usage::remaining_percent(w, now),
                w.resets_at,
                now,
                last_resets_at,
                fired_1,
                fired_2,
            );
            let iso = chrono::Local
                .timestamp_opt(w.resets_at, 0)
                .single()
                .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, false))
                .unwrap_or_default();
            quota_window_row(
                w.label,
                // 窗口称呼按当前语言出（第 2 波三语）。
                &agentbell_core::usage::window_display_name_lang(w.window_minutes, lang),
                used,
                remaining,
                w.resets_at,
                &iso,
                alerted_1,
                alerted_2,
            )
        })
        .collect();
    json!({
        "supported": true,
        "available": true,
        "note": "",
        "agent": snapshot.agent,
        "observed_at": snapshot.observed_at,
        "windows": windows,
    })
}

/// 主界面 Codex 用量快照（概览）。
#[tauri::command]
pub async fn main_quota(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<Value, String> {
    crate::win::require_settings_window(&window)?;
    Ok(main_quota_inner(state.inner().as_ref()).await)
}

// ---------------- 主界面专用操作 ----------------

/// main_ack 的实质逻辑：按主界面来源撤销这一条——托盘角标与常驻指示照常
/// 刷新，右下角角落卡片不受影响（产品决定 3）。
pub fn main_ack_inner(state: &AppState, id: &str) -> Value {
    state.dismiss_for(id, "main:ack", UiSource::Main);
    json!({ "ok": true, "pending": state.pending() })
}

/// 主界面「单条确认」。
#[tauri::command]
pub fn main_ack(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    id: String,
) -> Result<Value, String> {
    crate::win::require_settings_window(&window)?;
    Ok(main_ack_inner(state.inner().as_ref(), &id))
}

/// main_ack_all 的实质逻辑：清单一次清空，遮罩照常收起，托盘角标与常驻指示
/// 刷新；右下角角落卡片不受影响。
pub fn main_ack_all_inner(state: &AppState) -> Value {
    state.ack_all_for("main:ack_all", UiSource::Main);
    json!({ "ok": true, "pending": state.pending() })
}

/// 主界面「全部确认」。
#[tauri::command]
pub fn main_ack_all(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<Value, String> {
    crate::win::require_settings_window(&window)?;
    Ok(main_ack_all_inner(state.inner().as_ref()))
}

/// main_open_session 的实质逻辑：按 id 找到这条提醒（正在展示的或待处理清单
/// 里的）走既有落点链；跳成功提醒随之撤销（主界面来源，不碰角落卡片）。
/// 返回成功或失败原因（按当前语言，第 2 波三语），页面直接展示给用户。
pub fn main_open_session_inner(state: &AppState, id: &str) -> Value {
    use agentbell_core::i18n::{t, Key};
    let lang = state.effective_language();
    // 空编号不是「没指定」：角落侧入口的「没指定编号」语义是去碰正在展示的
    // 卡片，主界面的跳回必须点名到条——空编号直接如实报错，绝不回退去碰
    // 右下角角落卡片正挂着的那条。
    if id.trim().is_empty() {
        return json!({ "ok": false, "error": t(Key::JumpNoId, lang) });
    }
    let ok = crate::win::open_session_inner(state, Some(id.to_string()), UiSource::Main);
    if ok {
        json!({ "ok": true })
    } else {
        json!({ "ok": false, "error": t(Key::JumpNotFound, lang) })
    }
}

/// 主界面「跳回对话」。
#[tauri::command]
pub fn main_open_session(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    id: String,
) -> Result<Value, String> {
    crate::win::require_settings_window(&window)?;
    Ok(main_open_session_inner(state.inner().as_ref(), &id))
}

/// main_open_history_entry 的实质逻辑：按 id 从历史留底里找回那条记录走既有
/// 落点链。历史条目不在待处理清单里，没有撤销动作；返回成功或失败原因
/// （按当前语言，第 2 波三语）。
pub fn main_open_history_entry_inner(state: &AppState, id: &str) -> Value {
    use agentbell_core::i18n::{t, Key};
    let ok = crate::win::open_history_entry_inner(state, id, UiSource::Main);
    if ok {
        json!({ "ok": true })
    } else {
        json!({ "ok": false, "error": t(Key::JumpHistoryNotFound, state.effective_language()) })
    }
}

/// 主界面「从历史跳回」。
#[tauri::command]
pub fn main_open_history_entry(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    id: String,
) -> Result<Value, String> {
    crate::win::require_settings_window(&window)?;
    Ok(main_open_history_entry_inner(state.inner().as_ref(), &id))
}

/// main_show_last 的实质逻辑：保留角落行为——与托盘「显示最后一条」完全
/// 一致，在右下角弹完整卡片（产品决定 3：这条不收进主界面）。额外返回
/// `shown` 表示当前是否确实有最后一条提醒可展示，便于主界面给出诚实回执。
pub fn main_show_last_inner(state: &AppState) -> Value {
    let shown = crate::state::lock_or_recover(&state.last).is_some();
    state.show_last();
    json!({ "ok": true, "shown": shown })
}

/// 主界面「看最后一条」。
#[tauri::command]
pub fn main_show_last(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<Value, String> {
    crate::win::require_settings_window(&window)?;
    Ok(main_show_last_inner(state.inner().as_ref()))
}

/// main_mute 的实质逻辑：分钟数，0 为取消静音（含一键暂停）。返回静音状态
/// 与剩余秒数，页面直接拿来重画运行状态块。
pub fn main_mute_inner(state: &AppState, minutes: u64) -> Value {
    state.mute_for_minutes(minutes);
    json!({
        "ok": true,
        "muted": state.muted_now(),
        "mute_remaining_secs": state.mute_remaining_secs(),
    })
}

/// 主界面「静音」。
#[tauri::command]
pub fn main_mute(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    minutes: u64,
) -> Result<Value, String> {
    crate::win::require_settings_window(&window)?;
    Ok(main_mute_inner(state.inner().as_ref(), minutes))
}

/// main_set_meeting 的实质逻辑：分钟数 30/60/120 三档（界外值回落 1 小时，
/// 与托盘菜单同一套校验），0 为关闭。返回会议模式状态与剩余秒数。
pub fn main_set_meeting_inner(state: &AppState, minutes: u64) -> Value {
    if minutes == 0 {
        state.cancel_meeting_mode();
    } else {
        state.start_meeting_mode(minutes);
    }
    json!({
        "ok": true,
        "meeting": state.meeting_active(),
        "meeting_remaining_secs": state.meeting_remaining_secs(),
    })
}

/// 主界面「会议模式」。
#[tauri::command]
pub fn main_set_meeting(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    minutes: u64,
) -> Result<Value, String> {
    crate::win::require_settings_window(&window)?;
    Ok(main_set_meeting_inner(state.inner().as_ref(), minutes))
}

// ---------------- 概览 · 最近 N 天活跃度统计 ----------------

/// `main_activity_stats` 的实质逻辑：在后台工作线程读取 `history_file`，
/// 复用 `agentbell_core::history_stats::compute_activity_stats` 生成统计快照，
/// 并按当前生效语言补齐助手显示名。
pub async fn main_activity_stats_inner(state: &AppState, days: Option<u32>) -> Value {
    let path = crate::state::lock_or_recover(&state.history_file).clone();
    let privacy = crate::state::lock_or_recover(&state.settings).privacy_hide_details;
    let lang = state.effective_language();
    let days = days.unwrap_or(7).clamp(1, 90);
    let stats = tauri::async_runtime::spawn_blocking(move || {
        let records = agentbell_core::history_stats::read_history_records(&path);
        agentbell_core::history_stats::compute_activity_stats(&records, days, chrono::Local::now())
    })
    .await
    .unwrap_or_else(|_| {
        agentbell_core::history_stats::compute_activity_stats(&[], days, chrono::Local::now())
    });
    let top_agents: Vec<Value> = stats
        .top_agents
        .iter()
        .map(|entry| {
            json!({
                "id": entry.agent,
                "name": agentbell_core::i18n::translate_agent_name(
                    lang,
                    agentbell_core::event::agent_display_name(&entry.agent),
                ),
                "count": entry.count,
            })
        })
        .collect();
    let top_projects = if privacy {
        Vec::new()
    } else {
        stats.top_projects
    };
    json!({
        "days": stats.days,
        "total": stats.total,
        "today": stats.today,
        "by_level": stats.by_level,
        "daily": stats.daily,
        "top_agents": top_agents,
        "top_projects": top_projects,
        "peak_hour": stats.peak_hour,
        "privacy": privacy,
    })
}

/// 主界面概览「最近 7 天活跃度」统计。
#[tauri::command]
pub async fn main_activity_stats(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    days: Option<u32>,
) -> Result<Value, String> {
    crate::win::require_settings_window(&window)?;
    Ok(main_activity_stats_inner(state.inner().as_ref(), days).await)
}

// ---------------- 概览 · 本机状态与接入健康 ----------------

const MAX_HEALTH_MARKER_BYTES: u64 = 2 * 1024 * 1024;
const MAX_SCAN_DEPTH: usize = 8;

fn file_contains_marker(path: &std::path::Path, marker: &str) -> bool {
    agentbell_core::history_stats::read_bounded_lossy(path, MAX_HEALTH_MARKER_BYTES)
        .map(|s| s.contains(marker))
        .unwrap_or(false)
}

fn count_files_in(dir: &std::path::Path) -> usize {
    count_files_in_depth(dir, 0)
}

fn count_files_in_depth(dir: &std::path::Path, depth: usize) -> usize {
    if depth > MAX_SCAN_DEPTH {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut count = 0usize;
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_file() {
            count += 1;
        } else if ft.is_dir() && depth < MAX_SCAN_DEPTH {
            count += count_files_in_depth(&entry.path(), depth + 1);
        }
    }
    count
}

/// 只读探测本机已接入哪些 AI 助手（根据常见配置文件中的 AgentBell 标记判定）。
pub fn detect_installed_integrations(
    home: Option<&std::path::Path>,
    data_dir: &std::path::Path,
) -> Vec<&'static str> {
    let mut found = Vec::new();
    if let Some(home) = home {
        if file_contains_marker(
            &home.join(".zcode").join("cli").join("config.json"),
            "agentbell",
        ) || file_contains_marker(
            &home.join(".zcode").join("cli").join("settings.json"),
            "agentbell",
        ) || home
            .join(".zcode")
            .join("skills")
            .join("agentbell-notify")
            .join("SKILL.md")
            .is_file()
        {
            found.push("zcode");
        }
        if file_contains_marker(&home.join(".claude").join("settings.json"), "agentbell") {
            found.push("claudecode");
        }
        if file_contains_marker(
            &home
                .join(".qoder-cn")
                .join("plugins")
                .join("installed_plugins_v2.json"),
            "agentbell",
        ) {
            found.push("qodercn");
        }
        if file_contains_marker(
            &home
                .join(".workbuddy")
                .join("plugins")
                .join("installed_plugins.json"),
            "agentbell",
        ) {
            found.push("workbuddy");
        }
        let codex_cfg = std::env::var_os("CODEX_HOME")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| home.join(".codex"))
            .join("config.toml");
        if file_contains_marker(&codex_cfg, "agentbell") {
            found.push("codex");
        }
        if file_contains_marker(&home.join(".trae-cn").join("hooks.json"), "agentbell")
            || file_contains_marker(&home.join(".trae").join("hooks.json"), "agentbell")
        {
            found.push("trae");
        }
    }
    if data_dir
        .join("plugins")
        .join("dsh")
        .join("package.json")
        .is_file()
    {
        found.push("dsh");
    }
    found
}

pub async fn main_health_summary_inner(state: &AppState) -> Value {
    let history_path = crate::state::lock_or_recover(&state.history_file).clone();
    let snoozed = state.snoozed_count();
    let autostart = crate::state::lock_or_recover(&state.settings).autostart;
    let data_dir = agentbell_core::paths::data_dir();
    let data_dir_str = data_dir.to_string_lossy().into_owned();
    let home = agentbell_core::paths::home_dir();
    let summary = tauri::async_runtime::spawn_blocking(move || {
        let integrations = detect_installed_integrations(home.as_deref(), &data_dir);
        let trae_cc_overlap =
            integrations.contains(&"trae") && integrations.contains(&"claudecode");
        let integrity = agentbell_core::history_stats::inspect_history_integrity(&history_path);
        let backup_files = count_files_in(&data_dir.join("backups"));
        let spool_files = count_files_in(&data_dir.join("spool"));
        let custom_sounds = count_files_in(&data_dir.join("sounds"));
        (
            integrations,
            trae_cc_overlap,
            integrity.valid_records,
            integrity.invalid_lines,
            backup_files,
            spool_files,
            custom_sounds,
        )
    })
    .await
    .unwrap_or_else(|_| (Vec::new(), false, 0, 0, 0, 0, 0));

    json!({
        "integrations": summary.0,
        "trae_cc_overlap": summary.1,
        "autostart": autostart,
        "history_records": summary.2,
        "history_invalid_lines": summary.3,
        "backup_files": summary.4,
        "spool_files": summary.5,
        "custom_sounds": summary.6,
        "snoozed": snoozed,
        "data_dir": data_dir_str,
    })
}

#[tauri::command]
pub async fn main_health_summary(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<Value, String> {
    crate::win::require_settings_window(&window)?;
    Ok(main_health_summary_inner(state.inner().as_ref()).await)
}

pub async fn main_repair_history_inner(state: &AppState) -> Result<Value, String> {
    let history_path = crate::state::lock_or_recover(&state.history_file).clone();
    let keep_days = {
        let days = crate::state::lock_or_recover(&state.settings).history_keep_days;
        (days > 0).then_some(days)
    };
    let plan = tauri::async_runtime::spawn_blocking(move || {
        crate::history::repair_file(&history_path, keep_days)
    })
    .await
    .map_err(|e| e.to_string())??;
    crate::pipe::log(&format!(
        "history repaired kept={} corrupt={} expired={} empty={} backed_up={}",
        plan.kept_records,
        plan.corrupt_removed,
        plan.expired_removed,
        plan.empty_removed,
        plan.backed_up
    ));
    if plan.corrupt_removed + plan.expired_removed + plan.empty_removed > 0 {
        crate::win::main_refresh(state, "reminder");
    }
    serde_json::to_value(plan).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn main_repair_history(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<Value, String> {
    crate::win::require_settings_window(&window)?;
    main_repair_history_inner(state.inner().as_ref()).await
}

/// 生成脱敏的本机纯文本诊断摘要（不含用户目录、对话标题、正文与项目路径）。
pub async fn main_diagnostics_text_inner(state: &AppState) -> String {
    let health = main_health_summary_inner(state).await;
    let integrations = health["integrations"]
        .as_array()
        .map(|arr| {
            let names: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
            if names.is_empty() {
                "none".to_string()
            } else {
                names.join(", ")
            }
        })
        .unwrap_or_else(|| "none".to_string());
    format!(
        "AgentBell Diagnostics\n\
version: {}\n\
os: {}/{}\n\
language: {}\n\
autostart: {}\n\
integrations: {}\n\
trae_cc_overlap: {}\n\
pending: {}\n\
snoozed: {}\n\
muted: {}\n\
paused: {}\n\
meeting: {}\n\
history_records: {}\n\
history_invalid_lines: {}\n\
backup_files: {}\n\
spool_files: {}\n\
custom_sounds: {}\n",
        agentbell_core::VERSION,
        std::env::consts::OS,
        std::env::consts::ARCH,
        state.effective_language().code(),
        health["autostart"].as_bool().unwrap_or(false),
        integrations,
        health["trae_cc_overlap"].as_bool().unwrap_or(false),
        state.pending(),
        state.snoozed_count(),
        state.is_muted(),
        state.paused_active(),
        state.meeting_active(),
        health["history_records"].as_u64().unwrap_or(0),
        health["history_invalid_lines"].as_u64().unwrap_or(0),
        health["backup_files"].as_u64().unwrap_or(0),
        health["spool_files"].as_u64().unwrap_or(0),
        health["custom_sounds"].as_u64().unwrap_or(0),
    )
}

#[tauri::command]
pub async fn main_diagnostics_text(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<String, String> {
    crate::win::require_settings_window(&window)?;
    Ok(main_diagnostics_text_inner(state.inner().as_ref()).await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::EventOrigin;
    use std::sync::mpsc;

    fn reminder(id: &str, agent: &str, cwd: &str, level: u8, title: &str) -> Reminder {
        Reminder {
            id: id.into(),
            agent: agent.into(),
            agent_name: "WorkBuddy".into(),
            event: "needs_input".into(),
            event_label: "需要确认".into(),
            level,
            title: title.into(),
            project: "proj".into(),
            session_id: format!("s-{id}"),
            session_short: "sh".into(),
            cwd: cwd.into(),
            handoff: "session".into(),
            message: String::new(),
            occurred_at: "2026-11-28T10:00:00+08:00".into(),
            duplicates: 1,
            transient: false,
            tool_confirm: None,
            privacy_masked: None,
        }
    }

    fn state() -> Arc<AppState> {
        let (tx, _rx) = mpsc::channel();
        let state = AppState::new(tx);
        *state.settings.lock().unwrap() = crate::settings::Settings::default();
        let dir = std::env::temp_dir().join(format!("agentbell-mainui-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        *state.history_file.lock().unwrap() = dir.join("reminders.jsonl");
        state
    }

    /// 行字段：统一行含编号、助手、级别、标题、正文、项目、目录、会话、时间、
    /// 重复次数与能否跳回；落点为空时「能否跳回」如实为否。
    #[test]
    fn row_exposes_every_field_and_can_open_flag() {
        let mut r = reminder("r1", "workbuddy", r"E:\proj", 2, "标题");
        r.message = "正文".into();
        r.duplicates = 3;
        let v = row(&r);
        assert_eq!(v["id"], "r1");
        assert_eq!(v["agent"], "workbuddy");
        assert_eq!(v["agent_name"], "WorkBuddy");
        assert_eq!(v["event"], "needs_input");
        assert_eq!(v["event_label"], "需要确认");
        assert_eq!(v["level"], 2);
        assert_eq!(v["title"], "标题");
        assert_eq!(v["message"], "正文");
        assert_eq!(v["project"], "proj");
        assert_eq!(v["cwd"], r"E:\proj");
        assert_eq!(v["session_id"], "s-r1");
        assert_eq!(v["occurred_at"], "2026-11-28T10:00:00+08:00");
        assert_eq!(v["duplicates"], 3);
        assert_eq!(v["can_open"], true);
        r.handoff = String::new();
        assert_eq!(row(&r)["can_open"], false, "落点为空＝跳不回去");
    }

    /// main_pending：整份原始数据与防窥档一起给；原始数据不被脱敏（展示遮蔽
    /// 归页面管，「临时显示」开关才有意义）。
    #[test]
    fn main_pending_returns_raw_items_with_privacy_flag() {
        let st = state();
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-pending", "title_hint": "清单验收",
                "message": "正文不脱敏"
            }),
            EventOrigin::Live,
        );
        let out = main_pending_inner(&st);
        let items = out["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["message"], "正文不脱敏");
        assert_eq!(out["privacy"], false, "防窥默认关");
        st.settings.lock().unwrap().privacy_hide_details = true;
        let out = main_pending_inner(&st);
        assert_eq!(out["privacy"], true, "防窥开着时把档位带给页面");
        assert_eq!(out["items"][0]["message"], "正文不脱敏", "原始数据不脱敏");
    }

    /// 主界面列表行三语（复核第 2 条）：待处理与历史页签的展示字段
    /// （助手名/事件标签/标题/项目名）按当前语言现场翻译，简中档逐字不变；
    /// 真实目录名与外部原文原样保留；跳转仍按 id 定位原始数据。
    #[tokio::test]
    async fn main_list_rows_translate_by_language() {
        use crate::settings::UiLanguage;
        let st = state();
        // 打开出错提醒开关（默认关）：让 error 事件照常入清单与留底，
        // 才能覆盖「异常 / 異常 / Error」标签的翻译。
        st.settings.lock().unwrap().notify_errors = true;
        // 造两条占位词齐全的留底（generic 助手 + 无目录 → 「通用」占位助手名、
        // 「未命名项目」占位项目名）；needs_input 与 error 都入待处理清单。
        st.handle_event(
            json!({
                "kind": "event", "agent": "generic", "event": "needs_input",
                "session_id": "s-i18n-list", "cwd": "",
                "title_hint": "占位清单验收",
                "message": "外部原文说明"
            }),
            EventOrigin::Live,
        );
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "error",
                "session_id": "s-i18n-err", "cwd": "",
                "title_hint": "占位出错验收"
            }),
            EventOrigin::Live,
        );
        for (lang, agent_word, needs_input_label, error_label, project_word) in [
            (UiLanguage::ZhCn, "通用", "待处理", "异常", "未命名项目"),
            (UiLanguage::ZhTw, "一般", "待處理", "異常", "未命名專案"),
            (
                UiLanguage::En,
                "Generic",
                "Needs input",
                "Error",
                "Unnamed project",
            ),
            (
                UiLanguage::Ja,
                "汎用",
                "確認待ち",
                "エラー",
                "無題プロジェクト",
            ),
            (
                UiLanguage::Es,
                "General",
                "Requiere confirmación",
                "Error",
                "Proyecto sin nombre",
            ),
        ] {
            st.settings.lock().unwrap().ui_language = lang;
            // 待处理页签。
            let out = main_pending_inner(&st);
            let items = out["items"].as_array().unwrap();
            assert_eq!(items.len(), 2, "{lang:?}");
            assert_eq!(items[0]["agent_name"], agent_word, "{lang:?}");
            assert_eq!(items[0]["event_label"], needs_input_label, "{lang:?}");
            assert_eq!(items[0]["project"], project_word, "{lang:?}");
            assert_eq!(
                items[0]["message"], "外部原文说明",
                "{lang:?} 外部原文不翻译"
            );
            assert_eq!(items[1]["event_label"], error_label, "{lang:?}");
            // 历史页签：同一套出口翻译，最新的在前（error 条最新）。
            let history = main_history_inner(&st, None, None, None, None, Some(0), Some(50)).await;
            let rows = history["items"].as_array().unwrap();
            assert_eq!(rows.len(), 2, "{lang:?} 历史页签");
            assert_eq!(rows[0]["event_label"], error_label, "{lang:?} 历史页签");
            assert_eq!(rows[0]["agent_name"], "WorkBuddy", "{lang:?} 品牌名不翻译");
            assert_eq!(rows[1]["agent_name"], agent_word, "{lang:?} 历史页签");
            assert_eq!(rows[1]["project"], project_word, "{lang:?} 历史页签");
            // 跳转定位字段不受翻译影响（编号与会话标识原样）。
            assert_eq!(
                rows[0]["session_id"], "s-i18n-err",
                "{lang:?} 历史页签会话标识原样"
            );
        }
    }

    // ---------------- 历史筛选与分页 ----------------

    #[test]
    fn history_filter_matches_agent_level_keyword_and_project() {
        let entries = vec![
            reminder("h1", "workbuddy", r"E:\ProjA", 2, "登录页修复"),
            {
                let mut r = reminder("h2", "zcode", r"e:/proja/", 1, "构建脚本");
                r.message = "命令失败重试三次".into();
                r
            },
            reminder("h3", "zcode", r"D:\proj-b", 3, "发布出错"),
        ];
        // 助手精确匹配，最新的在前。
        let (items, total) =
            filter_history_page(entries.clone(), Some("zcode"), None, None, None, 0, 50);
        assert_eq!(total, 2);
        assert_eq!(items[0].id, "h3");
        assert_eq!(items[1].id, "h2");
        // 级别 0 视为不过滤。
        let (_, total) = filter_history_page(entries.clone(), None, None, Some(0), None, 0, 50);
        assert_eq!(total, 3);
        // 级别精确匹配。
        let (items, total) = filter_history_page(entries.clone(), None, None, Some(1), None, 0, 50);
        assert_eq!(total, 1);
        assert_eq!(items[0].id, "h2");
        // 关键词不区分大小写，命中标题与说明。
        let (items, _) =
            filter_history_page(entries.clone(), None, None, None, Some("登录页"), 0, 50);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "h1");
        let (items, _) =
            filter_history_page(entries.clone(), None, None, None, Some("失败"), 0, 50);
        assert_eq!(items[0].id, "h2", "说明里的词也算命中");
        // 项目按归一化目录比对：同一目录的不同写法算同一个。
        let (items, total) = filter_history_page(
            entries.clone(),
            None,
            Some(r"E:/PROJA\\"),
            None,
            None,
            0,
            50,
        );
        assert_eq!(total, 2);
        assert!(
            items.iter().all(|r| r.cwd.to_lowercase().contains("proja")),
            "两条都应来自同一个项目目录，实际 {:?}",
            items.iter().map(|r| r.cwd.as_str()).collect::<Vec<_>>()
        );
        // 空条件与空关键词都视为不过滤。
        let (_, total) = filter_history_page(entries, Some(""), None, None, Some("  "), 0, 50);
        assert_eq!(total, 3);
    }

    #[test]
    fn history_pagination_slices_newest_first() {
        let entries: Vec<Reminder> = (0..5)
            .map(|i| reminder(&format!("p{i}"), "workbuddy", r"E:\proj", 2, "分页"))
            .collect();
        // 文件序旧→新（p0 最旧），回看顺序最新的在前：第一页是 p4、p3。
        let (page, total) = filter_history_page(entries.clone(), None, None, None, None, 0, 2);
        assert_eq!(total, 5);
        let ids: Vec<&str> = page.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["p4", "p3"]);
        // 第二页接上，末页自动截短。
        let (page, total) = filter_history_page(entries.clone(), None, None, None, None, 2, 2);
        assert_eq!(total, 5);
        let ids: Vec<&str> = page.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["p2", "p1"]);
        // 偏移超出总数：空页，总数照报。
        let (page, total) = filter_history_page(entries.clone(), None, None, None, None, 9, 2);
        assert_eq!(total, 5);
        assert!(page.is_empty());
        // 条数 0 按 1 处理，不会一次拉回全部。
        let (page, _) = filter_history_page(entries, None, None, None, None, 0, 0);
        assert_eq!(page.len(), 1);
    }

    /// 「加载更多」的推进判定（纯逻辑，测试覆盖）：还有剩余给下一次偏移，
    /// 取完返回空；上一页为空页时无论偏移是否越过总数都返回空——起始位置
    /// 还小于总数也不许按原偏移原地反复空取。
    #[test]
    fn history_more_offset_advances_and_stops() {
        assert_eq!(
            history_more_offset(0, 2, 5),
            Some(2),
            "还有剩余给下一次偏移"
        );
        assert_eq!(history_more_offset(2, 2, 5), Some(4));
        assert_eq!(history_more_offset(4, 2, 5), None, "已取到总数：到底");
        assert_eq!(
            history_more_offset(5, 0, 5),
            None,
            "空页偏移越界：按到底处理"
        );
        assert_eq!(
            history_more_offset(0, 0, 5),
            None,
            "起始位置还小于总数的空页：不推进、不再加载"
        );
        assert_eq!(history_more_offset(2, 0, 5), None, "空页一律按到底处理");
        assert_eq!(history_more_offset(0, 0, 0), None, "空历史：无更多");
        assert_eq!(history_more_offset(3, 1, 3), None);
        assert_eq!(
            history_more_offset(0, 10, 5),
            None,
            "已取条数超过总数：不再推进"
        );
    }

    // ---------------- 助手与项目汇总 ----------------

    #[test]
    fn agents_projects_summary_counts_pending_muted_and_recent() {
        let mut h1 = reminder("h1", "workbuddy", r"E:\ProjA", 2, "甲");
        h1.occurred_at = "2026-11-28T12:00:00+08:00".into();
        let mut h2 = reminder("h2", "zcode", r"E:\ProjA", 1, "乙");
        h2.occurred_at = "2026-11-28T13:00:00+08:00".into();
        let h3 = reminder("h3", "zcode", r"D:\proj-b", 3, "丙");
        // 杂散标识不进助手清单（与设置页同一口径）。
        let h4 = reminder("h4", "mybot", r"D:\proj-b", 1, "杂散");
        // 文件序旧→新（按发生时间：h3/h4 10:00 → h1 12:00 → h2 13:00），
        // 翻成最新的在前再汇总。
        let mut latest = vec![h3, h4, h1, h2];
        latest.reverse();

        let mut pending = vec![reminder("p1", "zcode", r"E:\ProjA", 2, "挂着的一")];
        pending.push(reminder("p2", "zcode", r"D:\proj-b", 2, "挂着的二"));

        let out = summarize_agents_projects(
            latest,
            pending,
            &["workbuddy".to_string()],
            &[r"d:/proj-b".to_string()],
            2,
        );

        let agents = out["agents"].as_array().unwrap();
        // 按已知名单顺序：zcode 在前、workbuddy 在后；杂散标识不出现。
        let ids: Vec<&str> = agents.iter().map(|a| a["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["zcode", "workbuddy"]);
        let zcode = agents.iter().find(|a| a["id"] == "zcode").unwrap();
        assert_eq!(zcode["pending"], 2, "该助手的待处理条数");
        assert_eq!(zcode["muted"], false);
        assert_eq!(
            zcode["last_at"], "2026-11-28T13:00:00+08:00",
            "最近提醒时间"
        );
        let recent = zcode["recent"].as_array().unwrap();
        assert_eq!(recent.len(), 2, "每个助手最多带最近若干条历史");
        assert_eq!(recent[0]["id"], "h2", "最近的在前");
        let workbuddy = agents.iter().find(|a| a["id"] == "workbuddy").unwrap();
        assert_eq!(workbuddy["pending"], 0);
        assert_eq!(workbuddy["muted"], true, "被屏蔽的助手如实标出");

        let projects = out["projects"].as_array().unwrap();
        assert_eq!(projects.len(), 2, "同目录不同写法只算一个");
        let proja = projects
            .iter()
            .find(|p| p["cwd"].as_str().unwrap().contains("rojA"))
            .unwrap();
        assert_eq!(proja["pending"], 1);
        assert_eq!(proja["muted"], false);
        assert_eq!(proja["name"], "ProjA");
        let projb = projects
            .iter()
            .find(|p| p["cwd"].as_str().unwrap().contains("proj-b"))
            .unwrap();
        assert_eq!(projb["pending"], 1);
        assert_eq!(projb["muted"], true, "屏蔽清单里的目录换写法也算屏蔽中");
        // 项目条目与助手条目同形：也带最近若干条历史。
        let proja_recent = proja["recent"].as_array().unwrap();
        assert_eq!(proja_recent.len(), 2, "该项目的最近历史条数");
        assert_eq!(proja_recent[0]["id"], "h2", "最近的在前");
        // 历史里已不见、但仍在屏蔽清单里的目录也列出来（随时可解除）。
        let out2 = summarize_agents_projects(
            vec![reminder("only", "zcode", r"E:\other", 1, "别处")],
            Vec::new(),
            &[],
            &[r"E:\gone".to_string()],
            5,
        );
        let projects2 = out2["projects"].as_array().unwrap();
        assert!(
            projects2
                .iter()
                .any(|p| p["cwd"].as_str().unwrap().contains("gone")),
            "屏蔽中的旧目录要留在列表里"
        );
    }

    /// 清空历史后还挂着待处理的助手与项目不能从汇总里消失：待处理清单本身
    /// 也是收集口径，「待处理」页签里数得出来的行这里都得在；最近提醒时间
    /// 从待处理条目补齐。
    #[test]
    fn summary_survives_history_clear_with_pending_only() {
        let mut p1 = reminder("p1", "workbuddy", r"E:\ProjA", 2, "挂着的一");
        p1.occurred_at = "2026-11-28T15:00:00+08:00".into();
        let mut p2 = reminder("p2", "zcode", r"D:\proj-b", 3, "挂着的二");
        p2.occurred_at = "2026-11-28T16:00:00+08:00".into();

        // 历史已清空（latest_first 为空），只剩当前待处理。
        let out = summarize_agents_projects(Vec::new(), vec![p2.clone(), p1], &[], &[], 5);

        let agents = out["agents"].as_array().unwrap();
        let ids: Vec<&str> = agents.iter().map(|a| a["id"].as_str().unwrap()).collect();
        assert!(
            ids.contains(&"zcode") && ids.contains(&"workbuddy"),
            "挂着待处理的助手要在列，实际 {ids:?}"
        );
        let zcode = agents.iter().find(|a| a["id"] == "zcode").unwrap();
        assert_eq!(zcode["pending"], 1);
        assert_eq!(
            zcode["last_at"], "2026-11-28T16:00:00+08:00",
            "最近时间从待处理补齐"
        );
        assert_eq!(
            zcode["recent"].as_array().unwrap().len(),
            0,
            "历史已清空：最近历史如实为空"
        );

        let projects = out["projects"].as_array().unwrap();
        assert_eq!(projects.len(), 2, "挂着待处理的项目要在列");
        let proja = projects
            .iter()
            .find(|p| p["cwd"].as_str().unwrap().contains("rojA"))
            .unwrap();
        assert_eq!(proja["pending"], 1);
        assert_eq!(proja["last_at"], "2026-11-28T15:00:00+08:00");

        // 两条来源并存时最近时间谁新算谁：历史里的 13:00、待处理里的 16:00，
        // 取待处理的更新时刻。
        let mut h = reminder("h1", "zcode", r"D:\proj-b", 1, "旧历史");
        h.occurred_at = "2026-11-28T13:00:00+08:00".into();
        let out2 = summarize_agents_projects(vec![h], vec![p2.clone()], &[], &[], 5);
        let projb = out2["projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["cwd"].as_str().unwrap().contains("proj-b"))
            .unwrap();
        assert_eq!(
            projb["last_at"], "2026-11-28T16:00:00+08:00",
            "历史与待处理并存时取更新的那个"
        );
    }

    /// 最近提醒时间的比较（纯逻辑）：两边都能解析取靠后的；只有一边能解析取
    /// 能解析的那边；都解析不了返回后者，不丢字段。
    #[test]
    fn newest_occurred_picks_the_later_parseable_time() {
        assert_eq!(
            newest_occurred("2026-11-28T10:00:00+08:00", "2026-11-28T11:00:00+08:00"),
            "2026-11-28T11:00:00+08:00"
        );
        assert_eq!(
            newest_occurred("2026-11-28T11:00:00+08:00", "2026-11-28T10:00:00+08:00"),
            "2026-11-28T11:00:00+08:00"
        );
        assert_eq!(
            newest_occurred("2026-11-28T10:00:00+08:00", "不是时间"),
            "2026-11-28T10:00:00+08:00",
            "一边解析不了取能解析的那边"
        );
        assert_eq!(
            newest_occurred("不是时间", "2026-11-28T10:00:00+08:00"),
            "2026-11-28T10:00:00+08:00"
        );
        assert_eq!(newest_occurred("甲", "乙"), "乙", "都解析不了返回后者");
        assert_eq!(
            newest_occurred("", "2026-11-28T10:00:00+08:00"),
            "2026-11-28T10:00:00+08:00"
        );
    }

    // ---------------- 主界面操作（按来源区分，纯内存状态） ----------------

    /// 主界面确认与角落确认的差别：都从待处理清单里撤掉这一条，但只有角落
    /// 来源会撤下正在展示的卡片；主界面来源时角落卡片原样留着，等它自己的
    /// 到点收起或用户点击。
    #[test]
    fn main_ack_leaves_corner_card_alone() {
        let st = state();
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-main-ack", "title_hint": "主界面确认验收"
            }),
            EventOrigin::Live,
        );
        let id = response["reminder_id"].as_str().unwrap().to_string();
        assert_eq!(st.pending(), 1);

        // 主界面来源：清单少一条，但正在展示的卡片（current）不动。
        let out = main_ack_inner(&st, &id);
        assert_eq!(out["ok"], true);
        assert_eq!(out["pending"], 0);
        assert!(
            !st.current_summary().is_null(),
            "主界面确认不得关闭角落卡片"
        );

        // 角落来源（老路）：撤同一条时正在展示的卡片随之收起。
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-card-ack", "title_hint": "角落确认验收"
            }),
            EventOrigin::Live,
        );
        let id2 = response["reminder_id"].as_str().unwrap().to_string();
        assert_eq!(st.pending(), 1);
        st.dismiss_for(&id2, "test:card", crate::state::UiSource::Card);
        assert_eq!(st.pending(), 0);
        assert!(
            st.current_summary().is_null(),
            "角落确认收起卡片（老路不变）"
        );
    }

    /// 主界面「全部确认」：清单清空、遮罩收起；角落卡片不动；角落来源（老路）
    /// 仍连卡片一起收。
    #[test]
    fn main_ack_all_clears_list_without_touching_corner_card() {
        let st = state();
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-all-1", "title_hint": "全部确认甲"
            }),
            EventOrigin::Live,
        );
        st.handle_event(
            json!({
                "kind": "event", "agent": "zcode", "event": "needs_input",
                "session_id": "s-all-2", "title_hint": "全部确认乙"
            }),
            EventOrigin::Live,
        );
        assert_eq!(st.pending(), 2);
        *st.mask_shown.lock().unwrap() = Some("whatever".into());

        let out = main_ack_all_inner(&st);
        assert_eq!(out["ok"], true);
        assert_eq!(out["pending"], 0);
        assert!(
            !st.current_summary().is_null(),
            "主界面全部确认不得关闭角落卡片"
        );
        assert!(st.mask_shown.lock().unwrap().is_none(), "遮罩照常收起");

        // 老路对照：角落来源清空时连正在展示的卡片一起收。
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-all-3", "title_hint": "全部确认丙"
            }),
            EventOrigin::Live,
        );
        st.ack_all("test:card");
        assert_eq!(st.pending(), 0);
        assert!(
            st.current_summary().is_null(),
            "角落全部确认收起卡片（老路不变）"
        );
    }

    /// 主界面「回到对话自动清卡」来源版：清单照清，角落卡片不动；后台轮询
    /// 走的角落来源版（老路）仍会收起对应卡片。
    #[test]
    fn main_clear_for_session_leaves_corner_card_alone() {
        let st = state();
        st.settings.lock().unwrap().back_to_chat_clear = true;
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-clear-main", "title_hint": "主界面清卡验收"
            }),
            EventOrigin::Live,
        );
        assert_eq!(st.pending(), 1);
        st.clear_for_session_for("s-clear-main", crate::state::UiSource::Main);
        assert_eq!(st.pending(), 0, "清单照清");
        assert!(
            !st.current_summary().is_null(),
            "主界面来源清卡不得关闭角落卡片"
        );

        // 老路对照：轮询触发的清卡仍收起对应卡片。
        st.handle_event(
            json!({
                "kind": "event", "agent": "zcode", "event": "needs_input",
                "session_id": "s-clear-card", "title_hint": "轮询清卡验收"
            }),
            EventOrigin::Live,
        );
        assert_eq!(st.pending(), 1);
        st.clear_for_session("s-clear-card");
        assert_eq!(st.pending(), 0);
        assert!(
            st.current_summary().is_null(),
            "回到对话自动清卡（角落老路）收起对应卡片"
        );
    }

    /// 主界面「跳回对话」失败时如实返回原因：找不到的编号不动作也不报成功。
    #[test]
    fn main_open_session_reports_failure_for_unknown_id() {
        let st = state();
        let out = main_open_session_inner(&st, "no-such-id");
        assert_eq!(out["ok"], false);
        assert!(
            out["error"].as_str().unwrap().contains("没找到"),
            "失败要带原因"
        );
    }

    /// 主界面「跳回对话」收到空编号：如实报错，绝不回退去碰角落卡片正挂着
    /// 的那条（空编号在角落侧入口里是「打开当前卡片」，主界面侧必须点名到条）。
    #[test]
    fn main_open_session_empty_id_never_touches_corner_card() {
        let st = state();
        // 角落正挂着一条重要提醒（current 有着落、清单里有一条）。
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-empty-id", "title_hint": "空编号验收"
            }),
            EventOrigin::Live,
        );
        assert_eq!(st.pending(), 1);
        assert!(!st.current_summary().is_null());

        // 空串与全空白编号：都如实报错。
        for id in ["", "   "] {
            let out = main_open_session_inner(&st, id);
            assert_eq!(out["ok"], false, "空编号「{id}」应报错");
            assert!(
                out["error"].as_str().unwrap().contains("编号"),
                "失败要说明是编号没给：{out}"
            );
        }
        // 角落卡片原样留着：清单不少一条、current 不被撤。
        assert_eq!(st.pending(), 1, "空编号不得误撤待处理");
        assert!(!st.current_summary().is_null(), "空编号不得误碰角落卡片");
    }

    /// 主界面「从历史跳回」失败时如实返回原因：找不到的编号与空编号都不报
    /// 成功、不碰任何角落状态。
    #[test]
    fn main_open_history_entry_reports_failure() {
        let st = state();
        // 历史为空：找不到就是找不到。
        let out = main_open_history_entry_inner(&st, "no-such-id");
        assert_eq!(out["ok"], false);
        assert!(
            out["error"].as_str().unwrap().contains("没找到"),
            "失败要带原因：{out}"
        );
        // 有历史但编号对不上，同样如实报错。
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-hist-open", "title_hint": "历史跳回验收"
            }),
            EventOrigin::Live,
        );
        assert_eq!(st.history_entries().len(), 1, "留底已写");
        let out = main_open_history_entry_inner(&st, "wrong-id");
        assert_eq!(out["ok"], false);
        assert!(out["error"].as_str().unwrap().contains("没找到"), "{out}");
        // 待处理清单与角落卡片不受失败回跳影响。
        assert_eq!(st.pending(), 1);
        assert!(!st.current_summary().is_null());
    }

    /// 主界面「静音」与「会议模式」：分钟数生效、0 取消，返回状态与剩余秒数。
    /// 会议模式第三档 120 分钟（产品决定 9），旧的 180 分钟档不再合法。
    #[test]
    fn main_mute_and_meeting_roundtrip() {
        let st = state();
        let out = main_mute_inner(&st, 30);
        assert_eq!(out["muted"], true);
        assert!(out["mute_remaining_secs"].as_u64().unwrap() > 0);
        let out = main_mute_inner(&st, 0);
        assert_eq!(out["muted"], false);
        assert_eq!(out["mute_remaining_secs"], serde_json::Value::Null);

        let out = main_set_meeting_inner(&st, 120);
        assert_eq!(out["meeting"], true);
        let secs = out["meeting_remaining_secs"].as_u64().unwrap();
        assert!(
            (7200 - 5..=7200).contains(&secs),
            "第三档应为 2 小时，实际 {secs} 秒"
        );
        // 界外值回落 1 小时（后台校验与托盘菜单同一套口径）。
        let out = main_set_meeting_inner(&st, 180);
        let secs = out["meeting_remaining_secs"].as_u64().unwrap();
        assert!(
            (3600 - 5..=3600).contains(&secs),
            "180 已不是合法档，应回落 1 小时，实际 {secs} 秒"
        );
        let out = main_set_meeting_inner(&st, 0);
        assert_eq!(out["meeting"], false);
    }

    // ---------------- Codex 用量快照的空态与窗口行 ----------------

    /// 没装 Codex / 没有可用快照两种情况都给一句说明（按当前语言三语，
    /// 第 2 波），windows 恒为空。
    #[test]
    fn quota_unavailable_states_carry_honest_notes() {
        use agentbell_core::i18n::Lang;
        let missing = quota_unavailable(false, Lang::ZhCn);
        assert_eq!(missing["supported"], false);
        assert_eq!(missing["available"], false);
        assert!(missing["note"].as_str().unwrap().contains("Codex"));
        assert!(missing["windows"].as_array().unwrap().is_empty());

        let no_snapshot = quota_unavailable(true, Lang::ZhCn);
        assert_eq!(no_snapshot["supported"], true);
        assert_eq!(no_snapshot["available"], false);
        assert!(!no_snapshot["note"].as_str().unwrap().is_empty());
        assert!(no_snapshot["windows"].as_array().unwrap().is_empty());

        // 三语说明各成句且不含其它语言版本（繁中不得混入简体字形）。
        let zh_tw_note = quota_unavailable(false, Lang::ZhTw);
        let zh_tw = zh_tw_note["note"].as_str().unwrap();
        assert!(zh_tw.contains("本機"), "{zh_tw}");
        assert!(!zh_tw.contains('没'), "{zh_tw}");
        let en_note = quota_unavailable(true, Lang::En);
        let en = en_note["note"].as_str().unwrap();
        assert!(en.contains("snapshot"), "{en}");
        // 日语与西班牙语说明各成句。
        let ja_note = quota_unavailable(false, Lang::Ja);
        let ja = ja_note["note"].as_str().unwrap();
        assert!(ja.contains("クォータ"), "{ja}");
        let es_note = quota_unavailable(false, Lang::Es);
        let es = es_note["note"].as_str().unwrap();
        assert!(es.contains("cuota"), "{es}");
    }

    /// 窗口行：窗口名、显示名、已用与剩余百分比、重置时刻（原始秒数与本地
    /// 时间）与两档告警状态逐字段对上。
    #[test]
    fn quota_window_row_carries_all_fields() {
        let v = quota_window_row(
            "7d",
            "每周窗",
            93.4,
            7,
            1_800_000_000,
            "本地时间",
            true,
            false,
        );
        assert_eq!(v["label"], "7d");
        assert_eq!(v["display"], "每周窗");
        assert_eq!(v["used_percent"], 93.4);
        assert_eq!(v["remaining_percent"], 7);
        assert_eq!(v["resets_at"], 1_800_000_000);
        assert_eq!(v["resets_at_iso"], "本地时间");
        assert_eq!(v["alerted_tier1"], true);
        assert_eq!(v["alerted_tier2"], false);
    }

    /// 展示口径防自相矛盾：已过重置时刻的窗口已用归 0、剩余满额、旧告警标记
    /// 清否；未过期但换入新重置周期（落盘状态还是上轮的）时旧标记不作数；
    /// 同周期内按落盘状态如实展示。
    #[test]
    fn quota_window_display_never_mixes_old_cycle_with_reset() {
        const NOW: i64 = 1_800_000_000;
        // 造一个已过期（重置时刻已过去）与一个未过期（还有 1 天）的窗口。
        const EXPIRED: i64 = NOW - 60;
        const ACTIVE: i64 = NOW + 86_400;
        // 已过重置时刻：已用归 0、剩余满额、两档告警清否——不再出现
        // 「剩余 100% 但已用 85%、还标着已告警」的矛盾画面。
        assert_eq!(
            quota_window_display(85.0, 100, EXPIRED, NOW, EXPIRED, true, true),
            (0.0, 100, false, false)
        );
        // 未过期但落盘状态停在上一个重置周期（轮询还没跑到）：旧标记不作数。
        assert_eq!(
            quota_window_display(85.0, 15, ACTIVE, NOW, ACTIVE - 604_800, true, true),
            (85.0, 15, false, false)
        );
        // 从未评估过的窗口（落盘无记录，last_resets_at=0）：同样不带旧标记。
        assert_eq!(
            quota_window_display(85.0, 15, ACTIVE, NOW, 0, false, false),
            (85.0, 15, false, false)
        );
        // 同周期内：按落盘状态如实展示。
        assert_eq!(
            quota_window_display(85.0, 15, ACTIVE, NOW, ACTIVE, true, false),
            (85.0, 15, true, false)
        );
    }

    // ---------------- 历史全量读盘的隔离口径 ----------------

    /// main_history 走 state.history_file：把留底路径指到临时文件后，读盘
    /// 只碰临时文件（不读真实历史）。这里端到端走一遍「入账留底 → 筛选分页」。
    #[tokio::test]
    async fn main_history_reads_redirected_history_file() {
        let st = state();
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-hist", "title_hint": "历史筛选验收",
                "cwd": r"E:\ProjA"
            }),
            EventOrigin::Live,
        );
        st.handle_event(
            json!({
                "kind": "event", "agent": "zcode", "event": "needs_input",
                "session_id": "s-hist2", "title_hint": "历史筛选验收二",
                "cwd": r"D:\proj-b"
            }),
            EventOrigin::Live,
        );
        let out = main_history_inner(
            &st,
            Some("zcode".into()),
            None,
            None,
            None,
            Some(0),
            Some(10),
        )
        .await;
        assert_eq!(out["total"], 1);
        assert_eq!(out["items"][0]["agent"], "zcode");
        // 一页装得下时「加载更多」如实收起（has_more 由后台按统一口径给出）。
        assert_eq!(out["has_more"], false);
        // 防窥档在清单接口里给，历史接口照常全量数据。
        let all = main_history_inner(&st, None, None, None, None, Some(0), Some(10)).await;
        assert_eq!(all["total"], 2);
        // 每页只取 1 条时第一页装不下：还有下一页。
        let paged = main_history_inner(&st, None, None, None, None, Some(0), Some(1)).await;
        assert_eq!(paged["has_more"], true);
    }

    /// 主界面「看最后一条」：还没有收到过任何提醒时如实返回 shown=false，
    /// 收到提醒后再点返回 shown=true，方便前端给用户大白话回执。
    #[test]
    fn main_show_last_reports_whether_last_exists() {
        let st = state();
        let empty = main_show_last_inner(&st);
        assert_eq!(empty["ok"], true);
        assert_eq!(empty["shown"], false, "还没收到过提醒时 shown 应为 false");

        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-last", "title_hint": "最后一条验收"
            }),
            EventOrigin::Live,
        );
        let after = main_show_last_inner(&st);
        assert_eq!(after["ok"], true);
        assert_eq!(after["shown"], true, "有最后一条提醒时 shown 应为 true");
    }

    #[tokio::test]
    async fn main_activity_stats_reads_temp_history_file() {
        let dir =
            std::env::temp_dir().join(format!("agentbell-mainui-stats-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("reminders.jsonl");
        let now = chrono::Local::now().to_rfc3339();
        let line1 = json!({
            "id": "a1",
            "agent": "codex",
            "event": "completed",
            "level": 1,
            "title": "done",
            "cwd": r"E:\work\demo",
            "project": "demo",
            "occurred_at": now,
        });
        let line2 = json!({
            "id": "a2",
            "agent": "zcode",
            "event": "needs_input",
            "level": 2,
            "title": "ask",
            "cwd": r"E:\work\demo",
            "project": "demo",
            "occurred_at": now,
        });
        std::fs::write(&file, format!("{line1}\n{line2}\n")).unwrap();

        let st = state();
        *st.history_file.lock().unwrap() = file;
        let out = main_activity_stats_inner(&st, Some(7)).await;
        assert_eq!(out["days"], 7);
        assert_eq!(out["total"], 2);
        assert_eq!(out["today"], 2);
        assert_eq!(out["daily"].as_array().unwrap().len(), 7);
        assert_eq!(out["by_level"]["completed"], 1);
        assert_eq!(out["by_level"]["needs_input"], 1);
        assert_eq!(out["top_agents"].as_array().unwrap().len(), 2);
        assert_eq!(out["top_projects"][0]["project"], "demo");
        assert!(out["peak_hour"].is_array());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn detect_integrations_and_health_summary_work() {
        let dir =
            std::env::temp_dir().join(format!("agentbell-mainui-health-{}", uuid::Uuid::new_v4()));
        let home = dir.join("home");
        let data = dir.join("data");
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(home.join(".trae-cn")).unwrap();
        std::fs::create_dir_all(data.join("plugins").join("dsh")).unwrap();
        std::fs::write(home.join(".claude").join("settings.json"), "agentbell-cli").unwrap();
        std::fs::write(home.join(".trae-cn").join("hooks.json"), "agentbell-cli").unwrap();
        std::fs::write(data.join("plugins").join("dsh").join("package.json"), "{}").unwrap();

        let found = detect_installed_integrations(Some(&home), &data);
        assert!(found.contains(&"claudecode"));
        assert!(found.contains(&"trae"));
        assert!(found.contains(&"dsh"));

        let st = state();
        *st.history_file.lock().unwrap() = dir.join("missing.jsonl");
        let out = main_health_summary_inner(&st).await;
        assert!(out["integrations"].is_array());
        assert!(out["data_dir"].is_string());
        assert_eq!(out["snoozed"], 0);
        assert_eq!(out["history_invalid_lines"], 0);

        let mut deep = dir.join("depth");
        for i in 0..=MAX_SCAN_DEPTH + 2 {
            deep = deep.join(format!("d{i}"));
        }
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("too-deep.txt"), "x").unwrap();
        assert_eq!(count_files_in(&dir.join("depth")), 0);

        let hist = dir.join("reminders.jsonl");
        let valid = serde_json::json!({
            "id": "r1",
            "agent": "codex",
            "event": "completed",
            "level": 1,
            "occurred_at": chrono::Local::now().to_rfc3339(),
        });
        std::fs::write(&hist, format!("{valid}\n\n{{broken\n")).unwrap();
        *st.history_file.lock().unwrap() = hist.clone();
        *st.settings.lock().unwrap() = crate::settings::Settings::default();
        let before = main_health_summary_inner(&st).await;
        assert_eq!(before["history_records"], 1);
        assert_eq!(before["history_invalid_lines"], 1);

        let repaired = main_repair_history_inner(&st).await.unwrap();
        assert_eq!(repaired["kept_records"], 1);
        assert_eq!(repaired["corrupt_removed"], 1);
        assert_eq!(repaired["empty_removed"], 1);
        assert_eq!(repaired["backed_up"], true);
        assert!(dir.join("reminders.jsonl.bak").exists());

        let after = main_health_summary_inner(&st).await;
        assert_eq!(after["history_records"], 1);
        assert_eq!(after["history_invalid_lines"], 0);

        st.handle_event(
            json!({
                "kind": "event",
                "agent": "codex",
                "event": "needs_input",
                "session_id": "s-diag-secret",
                "title_hint": "SUPER-SECRET-TITLE",
                "message": "SUPER-SECRET-MESSAGE",
                "cwd": r"E:\private\SUPER-SECRET-PROJECT",
            }),
            crate::state::EventOrigin::Live,
        );
        let diag = main_diagnostics_text_inner(&st).await;
        assert!(diag.contains("AgentBell Diagnostics"));
        assert!(diag.contains(&format!("version: {}", agentbell_core::VERSION)));
        assert!(diag.contains(&format!(
            "os: {}/{}",
            std::env::consts::OS,
            std::env::consts::ARCH
        )));
        assert!(diag.contains("pending: 1"));
        assert!(diag.contains("history_records:"));
        assert!(!diag.contains("SUPER-SECRET-TITLE"));
        assert!(!diag.contains("SUPER-SECRET-MESSAGE"));
        assert!(!diag.contains("SUPER-SECRET-PROJECT"));
        assert!(!diag.contains("data_dir"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn main_snooze_and_wake_roundtrip() {
        let dir =
            std::env::temp_dir().join(format!("agentbell-mainui-snooze-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let st = state();
        *st.settings.lock().unwrap() = crate::settings::Settings::default();
        *st.history_file.lock().unwrap() = dir.join("reminders.jsonl");
        st.handle_event(
            json!({
                "kind": "event",
                "agent": "codex",
                "event": "needs_input",
                "session_id": "s-ui-1",
                "title_hint": "待暂缓一",
            }),
            crate::state::EventOrigin::Live,
        );
        st.handle_event(
            json!({
                "kind": "event",
                "agent": "zcode",
                "event": "needs_input",
                "session_id": "s-ui-2",
                "title_hint": "待暂缓二",
            }),
            crate::state::EventOrigin::Live,
        );
        let ids: Vec<String> = st.pending_items().into_iter().map(|r| r.id).collect();
        assert_eq!(main_snooze_inner(&st, "  ", 5)["ok"], false);
        let s1 = main_snooze_inner(&st, &ids[0], 5);
        assert_eq!(s1["ok"], true);
        assert_eq!(s1["snoozed"], 1);
        assert!(!s1["wake_at_display"].as_str().unwrap_or("").is_empty());
        let _ = main_snooze_inner(&st, &ids[1], 10);

        let pending = main_pending_inner(&st);
        let snz = pending["snoozed"].as_array().unwrap();
        assert_eq!(snz.len(), 2);
        assert!(snz[0]["wake_at_display"].as_str().is_some());

        let w1 = main_wake_snoozed_inner(&st, Some(&ids[0]));
        assert_eq!(w1["ok"], true);
        assert_eq!(w1["woken"], 1);
        assert_eq!(w1["snoozed"], 1);
        let w2 = main_wake_snoozed_inner(&st, None);
        assert_eq!(w2["ok"], true);
        assert_eq!(w2["woken"], 1);
        assert_eq!(w2["snoozed"], 0);
        assert_eq!(w2["pending"], 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn main_activity_stats_redacts_top_projects_in_privacy_mode_and_localizes_generic_agent()
    {
        let dir =
            std::env::temp_dir().join(format!("agentbell-mainui-privacy-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("reminders.jsonl");
        let now = chrono::Local::now().to_rfc3339();
        let line = json!({
            "id": "p1",
            "agent": "generic",
            "event": "completed",
            "level": 1,
            "title": "secret task",
            "cwd": r"E:\work\secret-proj",
            "project": "secret-proj",
            "occurred_at": now,
        });
        std::fs::write(&file, format!("{line}\n")).unwrap();

        let st = state();
        *st.history_file.lock().unwrap() = file;
        st.settings.lock().unwrap().privacy_hide_details = true;
        let out = main_activity_stats_inner(&st, Some(7)).await;
        assert_eq!(out["privacy"], true);
        assert_eq!(out["total"], 1);
        assert_eq!(out["today"], 1);
        assert_eq!(out["top_agents"].as_array().unwrap().len(), 1);
        assert!(out["top_projects"].as_array().unwrap().is_empty());

        let grouped = summarize_agents_projects_lang(
            vec![
                reminder("g1", "generic", r"E:\work\a", 1, "one"),
                reminder("c1", "codex", r"E:\work\b", 1, "two"),
            ],
            Vec::new(),
            &[],
            &[],
            3,
            agentbell_core::i18n::Lang::En,
        );
        let agents = grouped["agents"].as_array().unwrap();
        let generic_name = agents.iter().find(|a| a["id"] == "generic").unwrap()["name"]
            .as_str()
            .unwrap();
        let codex_name = agents.iter().find(|a| a["id"] == "codex").unwrap()["name"]
            .as_str()
            .unwrap();
        assert_eq!(generic_name, "Generic");
        assert_eq!(codex_name, "Codex");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filter_and_summary_match_mixed_case_agents() {
        let h1 = reminder("mc1", " Codex ", r"E:\work\a", 1, "one");
        let h2 = reminder("mc2", "codex", r"E:\work\a", 2, "two");
        let p1 = reminder("mp1", "CODEX", r"E:\work\a", 2, "wait");

        let (matched, total) = filter_history_page(
            vec![h1.clone(), h2.clone()],
            Some(" codex "),
            None,
            None,
            None,
            0,
            50,
        );
        assert_eq!(total, 2);
        assert_eq!(matched.len(), 2);

        let grouped = summarize_agents_projects_lang(
            vec![h2, h1],
            vec![p1],
            &[" Codex ".to_string()],
            &[],
            5,
            agentbell_core::i18n::Lang::En,
        );
        let agents = grouped["agents"].as_array().unwrap();
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0]["id"], "codex");
        assert_eq!(agents[0]["pending"], 1);
        assert_eq!(agents[0]["muted"], true);
        assert_eq!(agents[0]["recent"].as_array().unwrap().len(), 2);
    }
}
