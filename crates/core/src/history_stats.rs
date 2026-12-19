//! 共享提醒历史读取、筛选与活跃度统计（桌面端概览与命令行 `history` / `stats` 共用）。

use crate::event::agent_display_name;
use crate::i18n::{event_label_for, translate_agent_name, Lang};
use crate::util::{clean_text, project_name, truncate};
use chrono::{DateTime, Duration, Local, NaiveDate, Timelike};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

pub const MAX_HISTORY_READ_BYTES: u64 = 64 * 1024 * 1024;
const TOP_LIMIT: usize = 5;
const DIGEST_PROJECT_ITEM_LIMIT: usize = 20;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HistoryRecord {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub agent_name: String,
    #[serde(default)]
    pub event: String,
    #[serde(default)]
    pub event_label: String,
    #[serde(default)]
    pub level: u8,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub occurred_at: String,
    #[serde(default)]
    pub duplicates: u32,
}

#[derive(Debug, Default, Clone)]
pub struct HistoryFilter<'a> {
    pub agent: Option<&'a str>,
    pub project: Option<&'a str>,
    pub level: Option<u8>,
    pub keyword: Option<&'a str>,
    pub days: Option<u32>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, Default)]
pub struct LevelCounts {
    pub completed: usize,
    pub needs_input: usize,
    pub error: usize,
    pub other: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DailyBucket {
    pub date: String,
    pub label: String,
    pub total: usize,
    pub needs_input: usize,
    pub error: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct NamedCount {
    pub agent: String,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ProjectCount {
    pub project: String,
    pub cwd: String,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ActivityStats {
    pub days: u32,
    pub total: usize,
    pub today: usize,
    pub by_level: LevelCounts,
    pub daily: Vec<DailyBucket>,
    pub top_agents: Vec<NamedCount>,
    pub top_projects: Vec<ProjectCount>,
    pub peak_hour: Option<(u32, usize)>,
}

/// 归一化项目路径用于筛选与分组：统一斜杠、去尾斜杠（保留 `/` 与盘符根 `C:/`）、按 Windows 口径折小写。
pub fn normalize_project_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut s = trimmed.replace('\\', "/");
    while s.len() > 1 && s.ends_with('/') {
        let bytes = s.as_bytes();
        if bytes.len() == 3 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
            break;
        }
        s.pop();
    }
    let is_drive = s.len() >= 2 && s.as_bytes()[1] == b':' && s.as_bytes()[0].is_ascii_alphabetic();
    if cfg!(windows) || is_drive {
        s.to_lowercase()
    } else {
        s
    }
}

/// 归一化助手标识：去首尾空白并折 ASCII 小写，空白值落到 `generic`。
fn normalize_agent_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "generic".to_string()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

/// 有上限地读取文本文件并宽容解码 UTF-8：防止超大文件或半截坏字节阻断读取。
pub fn read_bounded_lossy(path: &Path, max_bytes: u64) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    file.take(max_bytes).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// 有上限地读取 `reminders.jsonl`：跳过空行与损坏行，按文件写入顺序（旧→新）返回。
pub fn read_history_records(path: &Path) -> Vec<HistoryRecord> {
    let Some(raw) = read_bounded_lossy(path, MAX_HISTORY_READ_BYTES) else {
        return Vec::new();
    };
    raw.lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<HistoryRecord>(line).ok())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HistoryIntegrity {
    pub exists: bool,
    pub valid_records: usize,
    pub invalid_lines: usize,
}

/// 统计 `reminders.jsonl` 中合法记录数与损坏行数（有大小上限，跳过空行）。
pub fn inspect_history_integrity(path: &Path) -> HistoryIntegrity {
    let Ok(file) = std::fs::File::open(path) else {
        return HistoryIntegrity::default();
    };
    if !matches!(file.metadata(), Ok(m) if m.is_file()) {
        return HistoryIntegrity {
            exists: true,
            valid_records: 0,
            invalid_lines: 1,
        };
    }
    let mut buf = Vec::new();
    if file
        .take(MAX_HISTORY_READ_BYTES.saturating_add(1))
        .read_to_end(&mut buf)
        .is_err()
    {
        return HistoryIntegrity {
            exists: true,
            valid_records: 0,
            invalid_lines: 1,
        };
    }
    let truncated = (buf.len() as u64) > MAX_HISTORY_READ_BYTES;
    if truncated {
        buf.truncate(MAX_HISTORY_READ_BYTES as usize);
        if let Some(pos) = buf.iter().rposition(|&b| b == b'\n') {
            buf.truncate(pos + 1);
        } else {
            buf.clear();
        }
    }
    let raw = String::from_utf8_lossy(&buf);
    let mut valid_records = 0usize;
    let mut invalid_lines = 0usize;
    for line in raw.lines().filter(|l| !l.trim().is_empty()) {
        if serde_json::from_str::<HistoryRecord>(line).is_ok() {
            valid_records += 1;
        } else {
            invalid_lines += 1;
        }
    }
    if truncated {
        invalid_lines += 1;
    }
    HistoryIntegrity {
        exists: true,
        valid_records,
        invalid_lines,
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, Default)]
pub struct HistoryRepairPlan {
    pub exists: bool,
    pub kept_records: usize,
    pub corrupt_removed: usize,
    pub expired_removed: usize,
    pub empty_removed: usize,
    pub backed_up: bool,
}

/// 预览或清理 `reminders.jsonl`：去除空行、损坏行及可选的过期记录；
/// `apply == true` 且确有改动时，先原子备份原文到 `<原路径>.bak` 再原子写回。
pub fn repair_history_file(
    path: &Path,
    keep_days: Option<u32>,
    now: DateTime<Local>,
    apply: bool,
) -> std::io::Result<HistoryRepairPlan> {
    repair_history_file_with_limit(path, keep_days, now, apply, MAX_HISTORY_READ_BYTES)
}

fn repair_history_file_with_limit(
    path: &Path,
    keep_days: Option<u32>,
    now: DateTime<Local>,
    apply: bool,
    max_bytes: u64,
) -> std::io::Result<HistoryRepairPlan> {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(HistoryRepairPlan::default());
        }
        Err(err) => return Err(err),
    };
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "history path is not a regular file",
        ));
    }
    if meta.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "history file exceeds maximum repair size",
        ));
    }
    let mut buf = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)?;
    if (buf.len() as u64) > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "history file exceeds maximum repair size",
        ));
    }
    let raw = String::from_utf8_lossy(&buf);
    let cutoff = keep_days
        .filter(|d| *d > 0)
        .map(|d| now - Duration::days(d as i64));

    let mut kept_lines: Vec<String> = Vec::new();
    let mut corrupt_removed = 0usize;
    let mut expired_removed = 0usize;
    let mut empty_removed = 0usize;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            empty_removed += 1;
            continue;
        }
        let Ok(record) = serde_json::from_str::<HistoryRecord>(trimmed) else {
            corrupt_removed += 1;
            continue;
        };
        if let Some(cutoff) = cutoff {
            if matches!(parse_local_time(&record.occurred_at), Some(dt) if dt < cutoff) {
                expired_removed += 1;
                continue;
            }
        }
        kept_lines.push(trimmed.to_string());
    }

    let needs_write = corrupt_removed > 0 || expired_removed > 0 || empty_removed > 0;
    let mut backed_up = false;
    if apply && needs_write {
        let mut backup_os = path.as_os_str().to_os_string();
        backup_os.push(".bak");
        let backup_path = std::path::PathBuf::from(backup_os);
        crate::util::atomic_write(&backup_path, &buf)?;
        backed_up = true;

        let mut cleaned = kept_lines.join("\n");
        if !cleaned.is_empty() {
            cleaned.push('\n');
        }
        crate::util::atomic_write(path, cleaned.as_bytes())?;
    }

    Ok(HistoryRepairPlan {
        exists: true,
        kept_records: kept_lines.len(),
        corrupt_removed,
        expired_removed,
        empty_removed,
        backed_up,
    })
}

/// CSV 字段安全转义：中和公式前缀并按 RFC 4180 包裹引号。
pub fn csv_field(raw: &str) -> String {
    let mut value = raw.to_string();
    if let Some(first) = value.chars().next() {
        if matches!(first, '=' | '+' | '-' | '@' | '\t' | '\r') {
            value.insert(0, '\'');
        }
    }
    if value.contains([',', '"', '\n', '\r']) {
        value = format!("\"{}\"", value.replace('"', "\"\""));
    }
    value
}

/// 把 RFC3339 时间戳转成本地「年-月-日 时:分:秒」；无法解析则保留原文。
pub fn occurred_display(at: &str) -> String {
    match DateTime::parse_from_rfc3339(at) {
        Ok(time) => time
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string(),
        Err(_) => at.to_string(),
    }
}

/// 把历史记录数组渲染成带 UTF-8 BOM 的五语 CSV 文本。
pub fn render_history_csv(records: &[HistoryRecord], lang: Lang) -> String {
    use crate::i18n::{t, translate_event_label, translate_project, translate_title, Key};
    let headers = [
        t(Key::CsvTime, lang),
        t(Key::CsvAgent, lang),
        t(Key::CsvType, lang),
        t(Key::CsvTitle, lang),
        t(Key::CsvProject, lang),
        t(Key::CsvMessage, lang),
        t(Key::CsvDuplicates, lang),
        t(Key::CsvWorkingDir, lang),
    ];
    let mut out = String::from("\u{feff}");
    out.push_str(
        &headers
            .iter()
            .map(|h| csv_field(h))
            .collect::<Vec<_>>()
            .join(","),
    );
    out.push('\n');
    for r in records {
        let agent_norm = normalize_agent_id(&r.agent);
        let agent_raw = if r.agent_name.is_empty() {
            agent_display_name(&agent_norm)
        } else {
            &r.agent_name
        };
        let event_norm = r.event.trim().to_ascii_lowercase();
        let event_text = if r.event_label.is_empty() {
            event_label_for(&event_norm, lang).to_string()
        } else {
            translate_event_label(lang, &r.event_label)
        };
        let project_text = translate_project(lang, &r.project)
            .unwrap_or(&r.project)
            .to_string();
        let cells = [
            occurred_display(&r.occurred_at),
            translate_agent_name(lang, agent_raw),
            event_text,
            translate_title(lang, &r.title),
            project_text,
            r.message.clone(),
            r.duplicates.max(1).to_string(),
            r.cwd.clone(),
        ];
        out.push_str(
            &cells
                .iter()
                .map(|c| csv_field(c))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push('\n');
    }
    out
}

fn parse_local_time(raw: &str) -> Option<DateTime<Local>> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.with_timezone(&Local))
}

/// 筛选历史记录并按「最新在前」返回。
pub fn filter_records(
    records: Vec<HistoryRecord>,
    filter: &HistoryFilter<'_>,
    now: DateTime<Local>,
) -> Vec<HistoryRecord> {
    let mut items = records;
    items.reverse();
    let agent = filter.agent.map(str::trim).filter(|s| !s.is_empty());
    let project_key = filter
        .project
        .map(normalize_project_key)
        .filter(|s| !s.is_empty());
    let project_key_lower = project_key.as_deref().map(str::to_lowercase);
    let level = filter.level.filter(|l| *l > 0);
    let needle = filter
        .keyword
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);
    let cutoff = filter
        .days
        .filter(|d| *d > 0)
        .map(|d| now - Duration::days(d as i64));

    items.retain(|r| {
        if let Some(agent) = agent {
            if !r.agent.eq_ignore_ascii_case(agent) {
                return false;
            }
        }
        if let Some(level) = level {
            if r.level != level {
                return false;
            }
        }
        if let Some((key, key_lower)) = project_key.as_deref().zip(project_key_lower.as_deref()) {
            let rec_key = normalize_project_key(&r.cwd);
            let name_match = !r.project.is_empty() && r.project.to_lowercase().contains(key_lower);
            if rec_key != key && !name_match {
                return false;
            }
        }
        if let Some(needle) = &needle {
            let haystack = format!("{}\n{}\n{}", r.title, r.message, r.project).to_lowercase();
            if !haystack.contains(needle) {
                return false;
            }
        }
        if let Some(cutoff) = cutoff {
            match parse_local_time(&r.occurred_at) {
                Some(dt) if dt < cutoff => return false,
                None => return false,
                Some(_) => {}
            }
        }
        true
    });
    items
}

/// 统计最近 `days` 天（钳制到 `1..=90`）的提醒活跃度（含当天）。
pub fn compute_activity_stats(
    records: &[HistoryRecord],
    days: u32,
    now: DateTime<Local>,
) -> ActivityStats {
    let days = days.clamp(1, 90);
    let today_date: NaiveDate = now.date_naive();
    let start_date = today_date - Duration::days((days - 1) as i64);

    let mut daily: Vec<DailyBucket> = (0..days)
        .map(|i| {
            let date = start_date + Duration::days(i as i64);
            DailyBucket {
                date: date.format("%Y-%m-%d").to_string(),
                label: date.format("%m-%d").to_string(),
                total: 0,
                needs_input: 0,
                error: 0,
            }
        })
        .collect();

    let mut by_level = LevelCounts::default();
    let mut agent_counts: HashMap<String, usize> = HashMap::new();
    let mut project_counts: HashMap<String, (String, String, usize)> = HashMap::new();
    let mut hour_counts = [0usize; 24];
    let mut total = 0usize;
    let mut today = 0usize;

    for record in records {
        let Some(dt) = parse_local_time(&record.occurred_at) else {
            continue;
        };
        let date = dt.date_naive();
        if date < start_date || date > today_date {
            continue;
        }
        let offset = (date - start_date).num_days() as usize;
        if offset >= daily.len() {
            continue;
        }
        total += 1;
        if date == today_date {
            today += 1;
        }
        let bucket = &mut daily[offset];
        bucket.total += 1;
        match record.event.trim().to_ascii_lowercase().as_str() {
            "completed" => by_level.completed += 1,
            "needs_input" => {
                by_level.needs_input += 1;
                bucket.needs_input += 1;
            }
            "error" => {
                by_level.error += 1;
                bucket.error += 1;
            }
            _ => match record.level {
                2 => {
                    by_level.needs_input += 1;
                    bucket.needs_input += 1;
                }
                3 => {
                    by_level.error += 1;
                    bucket.error += 1;
                }
                _ => by_level.other += 1,
            },
        }
        hour_counts[dt.hour() as usize] += 1;

        let agent_id = normalize_agent_id(&record.agent);
        *agent_counts.entry(agent_id).or_insert(0) += 1;

        let key = normalize_project_key(&record.cwd);
        if !key.is_empty() {
            let entry = project_counts.entry(key).or_insert_with(|| {
                let display = if !record.project.trim().is_empty() {
                    record.project.trim().to_string()
                } else {
                    crate::util::project_name(&record.cwd)
                };
                (display, record.cwd.clone(), 0)
            });
            entry.2 += 1;
            if entry.0.trim().is_empty() && !record.project.trim().is_empty() {
                entry.0 = record.project.trim().to_string();
            }
        }
    }

    let mut top_agents: Vec<NamedCount> = agent_counts
        .into_iter()
        .map(|(agent, count)| NamedCount { agent, count })
        .collect();
    top_agents.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.agent.cmp(&b.agent)));
    top_agents.truncate(TOP_LIMIT);

    let mut top_projects: Vec<ProjectCount> = project_counts
        .into_values()
        .map(|(project, cwd, count)| ProjectCount {
            project,
            cwd,
            count,
        })
        .collect();
    top_projects.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.project.cmp(&b.project))
            .then_with(|| a.cwd.cmp(&b.cwd))
    });
    top_projects.truncate(TOP_LIMIT);

    let peak_hour = hour_counts
        .iter()
        .enumerate()
        .filter(|(_, &count)| count > 0)
        .max_by(|(ha, ca), (hb, cb)| ca.cmp(cb).then_with(|| hb.cmp(ha)))
        .map(|(hour, &count)| (hour as u32, count));

    ActivityStats {
        days,
        total,
        today,
        by_level,
        daily,
        top_agents,
        top_projects,
        peak_hour,
    }
}

fn escape_md_cell(raw: &str) -> String {
    raw.replace(['\r', '\n'], " ").trim().replace('|', "\\|")
}

struct DigestLabels {
    title: &'static str,
    range: &'static str,
    empty: &'static str,
    summary: &'static str,
    metric_col: &'static str,
    value_col: &'static str,
    total: &'static str,
    today: &'static str,
    completed: &'static str,
    needs_input: &'static str,
    errors: &'static str,
    other: &'static str,
    peak_hour: &'static str,
    by_agent: &'static str,
    agent_col: &'static str,
    count_col: &'static str,
    by_project: &'static str,
    no_project: &'static str,
    unnamed: &'static str,
    more_fmt: &'static str,
}

fn digest_labels(lang: Lang) -> DigestLabels {
    match lang {
        Lang::ZhCn => DigestLabels {
            title: "AgentBell 提醒摘要",
            range: "时间范围",
            empty: "该时间范围内没有提醒记录。",
            summary: "汇总指标",
            metric_col: "指标",
            value_col: "数值",
            total: "合计",
            today: "今日",
            completed: "已完成",
            needs_input: "待确认",
            errors: "出错",
            other: "其他",
            peak_hour: "高峰时段",
            by_agent: "按助手统计",
            agent_col: "助手",
            count_col: "条数",
            by_project: "按项目明细",
            no_project: "未指定项目",
            unnamed: "未命名提醒",
            more_fmt: "另有 {n} 条较早记录未展开。",
        },
        Lang::ZhTw => DigestLabels {
            title: "AgentBell 提醒摘要",
            range: "時間範圍",
            empty: "此時間範圍內沒有提醒紀錄。",
            summary: "彙總指標",
            metric_col: "指標",
            value_col: "數值",
            total: "合計",
            today: "今日",
            completed: "已完成",
            needs_input: "待確認",
            errors: "出錯",
            other: "其他",
            peak_hour: "尖峰時段",
            by_agent: "依助理統計",
            agent_col: "助理",
            count_col: "筆數",
            by_project: "依專案明細",
            no_project: "未指定專案",
            unnamed: "未命名提醒",
            more_fmt: "另有 {n} 筆較早紀錄未展開。",
        },
        Lang::En => DigestLabels {
            title: "AgentBell Reminder Digest",
            range: "Date range",
            empty: "No reminders recorded in this date range.",
            summary: "Summary",
            metric_col: "Metric",
            value_col: "Value",
            total: "Total",
            today: "Today",
            completed: "Completed",
            needs_input: "Needs input",
            errors: "Errors",
            other: "Other",
            peak_hour: "Peak hour",
            by_agent: "By Assistant",
            agent_col: "Assistant",
            count_col: "Count",
            by_project: "By Project",
            no_project: "No project",
            unnamed: "Untitled reminder",
            more_fmt: "+{n} older entries omitted.",
        },
        Lang::Ja => DigestLabels {
            title: "AgentBell 通知サマリー",
            range: "対象期間",
            empty: "この期間の通知記録はありません。",
            summary: "集計",
            metric_col: "項目",
            value_col: "件数",
            total: "合計",
            today: "今日",
            completed: "完了",
            needs_input: "要確認",
            errors: "エラー",
            other: "その他",
            peak_hour: "ピーク時間帯",
            by_agent: "エージェント別",
            agent_col: "エージェント",
            count_col: "件数",
            by_project: "プロジェクト別明細",
            no_project: "プロジェクト未指定",
            unnamed: "無題の通知",
            more_fmt: "他に {n} 件の古い記録を省略しました。",
        },
        Lang::Es => DigestLabels {
            title: "Resumen de recordatorios de AgentBell",
            range: "Rango de fechas",
            empty: "No hay recordatorios registrados en este periodo.",
            summary: "Resumen",
            metric_col: "Métrica",
            value_col: "Valor",
            total: "Total",
            today: "Hoy",
            completed: "Completados",
            needs_input: "Por confirmar",
            errors: "Errores",
            other: "Otros",
            peak_hour: "Hora pico",
            by_agent: "Por asistente",
            agent_col: "Asistente",
            count_col: "Cantidad",
            by_project: "Por proyecto",
            no_project: "Sin proyecto",
            unnamed: "Recordatorio sin título",
            more_fmt: "+{n} registros anteriores omitidos.",
        },
    }
}

/// 生成五语 Markdown 提醒摘要（供 CLI `digest` 与桌面端「导出 Markdown 摘要」共用）。
pub fn render_markdown_digest(
    records: &[HistoryRecord],
    days: u32,
    now: DateTime<Local>,
    lang: Lang,
) -> String {
    let days = days.clamp(1, 90);
    let labels = digest_labels(lang);
    let today_date: NaiveDate = now.date_naive();
    let start_date = today_date - Duration::days((days - 1) as i64);
    let stats = compute_activity_stats(records, days, now);

    let mut out = String::new();
    out.push_str(&format!("# {}\n\n", labels.title));
    out.push_str(&format!(
        "{}: {} ~ {}\n\n",
        labels.range,
        start_date.format("%Y-%m-%d"),
        today_date.format("%Y-%m-%d")
    ));

    if stats.total == 0 {
        out.push_str(labels.empty);
        out.push('\n');
        return out;
    }

    out.push_str(&format!("## {}\n\n", labels.summary));
    out.push_str(&format!(
        "| {} | {} |\n| --- | --- |\n",
        labels.metric_col, labels.value_col
    ));
    out.push_str(&format!("| {} | {} |\n", labels.total, stats.total));
    out.push_str(&format!("| {} | {} |\n", labels.today, stats.today));
    out.push_str(&format!(
        "| {} | {} |\n",
        labels.completed, stats.by_level.completed
    ));
    out.push_str(&format!(
        "| {} | {} |\n",
        labels.needs_input, stats.by_level.needs_input
    ));
    out.push_str(&format!(
        "| {} | {} |\n",
        labels.errors, stats.by_level.error
    ));
    out.push_str(&format!(
        "| {} | {} |\n",
        labels.other, stats.by_level.other
    ));
    if let Some((hour, count)) = stats.peak_hour {
        out.push_str(&format!(
            "| {} | {hour:02}:00 ({count}) |\n",
            labels.peak_hour
        ));
    }

    type ProjectGroup<'a> = (String, Vec<(&'a HistoryRecord, DateTime<Local>)>);
    let mut agent_totals: HashMap<String, usize> = HashMap::new();
    let mut project_groups: HashMap<String, ProjectGroup<'_>> = HashMap::new();
    for record in records {
        let Some(dt) = parse_local_time(&record.occurred_at) else {
            continue;
        };
        let date = dt.date_naive();
        if date < start_date || date > today_date {
            continue;
        }
        let agent_id = normalize_agent_id(&record.agent);
        *agent_totals.entry(agent_id).or_insert(0) += 1;

        let norm = normalize_project_key(&record.cwd);
        let (group_key, display_name) = if norm.is_empty() {
            let trimmed = record.project.trim();
            if trimmed.is_empty() {
                ("__none__".to_string(), labels.no_project.to_string())
            } else {
                (
                    format!("name:{}", trimmed.to_lowercase()),
                    trimmed.to_string(),
                )
            }
        } else {
            let name = if !record.project.trim().is_empty() {
                record.project.trim().to_string()
            } else {
                project_name(&record.cwd)
            };
            (norm, name)
        };
        project_groups
            .entry(group_key)
            .or_insert_with(|| (display_name, Vec::new()))
            .1
            .push((record, dt));
    }

    let mut agent_rows: Vec<(String, usize)> = agent_totals.into_iter().collect();
    agent_rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    out.push_str(&format!("\n## {}\n\n", labels.by_agent));
    out.push_str(&format!(
        "| {} | {} |\n| --- | --- |\n",
        labels.agent_col, labels.count_col
    ));
    for (agent_id, count) in agent_rows {
        let display = escape_md_cell(&translate_agent_name(lang, agent_display_name(&agent_id)));
        out.push_str(&format!("| {display} | {count} |\n"));
    }

    let mut groups: Vec<ProjectGroup<'_>> = project_groups.into_values().collect();
    groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));

    out.push_str(&format!("\n## {}\n", labels.by_project));
    for (name, mut items) in groups {
        items.sort_by_key(|a| std::cmp::Reverse(a.1));
        out.push_str(&format!(
            "\n### {} ({})\n\n",
            escape_md_cell(&name),
            items.len()
        ));
        let overflow = items.len().saturating_sub(DIGEST_PROJECT_ITEM_LIMIT);
        for (record, dt) in items.into_iter().take(DIGEST_PROJECT_ITEM_LIMIT) {
            let ts = dt.format("%m-%d %H:%M");
            let agent_norm = normalize_agent_id(&record.agent);
            let agent_name =
                escape_md_cell(&translate_agent_name(lang, agent_display_name(&agent_norm)));
            let event_norm = record.event.trim().to_ascii_lowercase();
            let event_name = escape_md_cell(event_label_for(&event_norm, lang));
            let raw_title = clean_text(&record.title);
            let title = if raw_title.is_empty() {
                labels.unnamed.to_string()
            } else {
                escape_md_cell(&truncate(&raw_title, 80))
            };
            let msg_clean = clean_text(&record.message);
            if msg_clean.is_empty() {
                out.push_str(&format!("- `{ts}` [{agent_name} · {event_name}] {title}\n"));
            } else {
                let excerpt = escape_md_cell(&truncate(&msg_clean, 100));
                out.push_str(&format!(
                    "- `{ts}` [{agent_name} · {event_name}] {title} — {excerpt}\n"
                ));
            }
        }
        if overflow > 0 {
            out.push_str(&format!(
                "\n_{}_\n",
                labels.more_fmt.replace("{n}", &overflow.to_string())
            ));
        }
    }

    out
}

/// 按当前本机时间离线读取并筛选历史记录，返回 `(匹配总数, 截断后的最新条目)`。
pub fn query_history_now(
    path: &Path,
    filter: &HistoryFilter<'_>,
    limit: usize,
) -> (usize, Vec<HistoryRecord>) {
    let records = read_history_records(path);
    let filtered = filter_records(records, filter, Local::now());
    let total = filtered.len();
    let shown = filtered.into_iter().take(limit).collect();
    (total, shown)
}

/// 按当前本机时间离线计算最近 `days` 天的提醒活跃度。
pub fn activity_stats_now(path: &Path, days: u32) -> ActivityStats {
    let records = read_history_records(path);
    compute_activity_stats(&records, days, Local::now())
}

/// 按当前本机时间离线生成最近 `days` 天的五语 Markdown 提醒摘要。
pub fn render_digest_now(path: &Path, days: u32, lang: Lang) -> String {
    let records = read_history_records(path);
    render_markdown_digest(&records, days, Local::now(), lang)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn sample(
        id: &str,
        agent: &str,
        event: &str,
        level: u8,
        cwd: &str,
        project: &str,
        occurred_at: &str,
    ) -> HistoryRecord {
        HistoryRecord {
            id: id.into(),
            agent: agent.into(),
            event: event.into(),
            level,
            title: format!("title-{id}"),
            message: format!("msg-{id}"),
            cwd: cwd.into(),
            project: project.into(),
            occurred_at: occurred_at.into(),
            ..HistoryRecord::default()
        }
    }

    fn fixed_now() -> DateTime<Local> {
        Local
            .with_ymd_and_hms(2026, 12, 19, 14, 30, 0)
            .earliest()
            .unwrap()
    }

    #[test]
    fn read_history_records_skips_corrupt_lines_and_handles_missing_file() {
        let dir =
            std::env::temp_dir().join(format!("agentbell-hstats-test-{}", uuid::Uuid::new_v4()));
        assert!(read_history_records(&dir.join("missing.jsonl")).is_empty());
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("reminders.jsonl");
        std::fs::write(
            &path,
            "not json\n\n{\"id\":\"1\",\"agent\":\"codex\",\"event\":\"completed\",\"level\":1,\"occurred_at\":\"2026-12-19T10:00:00+08:00\"}\n{\"broken\":\n{\"id\":\"2\",\"agent\":\"zcode\",\"event\":\"error\",\"level\":3,\"occurred_at\":\"2026-12-19T11:00:00+08:00\"}\n",
        )
        .unwrap();
        let records = read_history_records(&path);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].id, "1");
        assert_eq!(records[1].id, "2");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn compute_activity_stats_buckets_levels_tops_and_peak_hour() {
        let now = fixed_now();
        let today_9 = now
            .date_naive()
            .and_hms_opt(9, 15, 0)
            .unwrap()
            .and_local_timezone(Local)
            .earliest()
            .unwrap()
            .to_rfc3339();
        let today_9b = now
            .date_naive()
            .and_hms_opt(9, 45, 0)
            .unwrap()
            .and_local_timezone(Local)
            .earliest()
            .unwrap()
            .to_rfc3339();
        let yest_14 = (now - Duration::days(1))
            .date_naive()
            .and_hms_opt(14, 0, 0)
            .unwrap()
            .and_local_timezone(Local)
            .earliest()
            .unwrap()
            .to_rfc3339();
        let old_10 = (now - Duration::days(10))
            .date_naive()
            .and_hms_opt(10, 0, 0)
            .unwrap()
            .and_local_timezone(Local)
            .earliest()
            .unwrap()
            .to_rfc3339();

        let records = vec![
            sample(
                "1",
                "codex",
                "completed",
                1,
                r"E:\work\alpha\",
                "alpha",
                &today_9,
            ),
            sample(
                "2",
                "codex",
                "needs_input",
                2,
                r"E:/work/alpha",
                "alpha",
                &today_9b,
            ),
            sample("3", "zcode", "error", 3, r"E:\work\beta", "beta", &yest_14),
            sample("4", "trae", "notify", 1, "", "", &yest_14),
            sample("5", "codex", "completed", 1, r"E:\work\old", "old", &old_10),
            sample(
                "6",
                "codex",
                "completed",
                1,
                r"E:\work\bad",
                "bad",
                "not-a-timestamp",
            ),
        ];

        let stats = compute_activity_stats(&records, 7, now);
        assert_eq!(stats.days, 7);
        assert_eq!(stats.daily.len(), 7);
        assert_eq!(stats.total, 4);
        assert_eq!(stats.today, 2);
        assert_eq!(
            stats.by_level,
            LevelCounts {
                completed: 1,
                needs_input: 1,
                error: 1,
                other: 1,
            }
        );
        assert_eq!(stats.daily[6].total, 2);
        assert_eq!(stats.daily[6].needs_input, 1);
        assert_eq!(stats.daily[5].total, 2);
        assert_eq!(stats.daily[5].error, 1);
        assert_eq!(
            stats.top_agents[0],
            NamedCount {
                agent: "codex".into(),
                count: 2
            }
        );
        // Tie break: "trae" < "zcode"
        assert_eq!(
            stats.top_agents[1],
            NamedCount {
                agent: "trae".into(),
                count: 1
            }
        );
        assert_eq!(
            stats.top_agents[2],
            NamedCount {
                agent: "zcode".into(),
                count: 1
            }
        );
        // Project normalization collapses alpha\ and alpha
        assert_eq!(stats.top_projects[0].project, "alpha");
        assert_eq!(stats.top_projects[0].count, 2);
        // Peak hour tie break: 9 has 2, 14 has 2 -> earlier hour 9 wins
        assert_eq!(stats.peak_hour, Some((9, 2)));
    }

    #[test]
    fn filter_records_applies_all_predicates_newest_first() {
        let now = fixed_now();
        let t1 = (now - Duration::hours(2)).to_rfc3339();
        let t2 = (now - Duration::days(3)).to_rfc3339();
        let records = vec![
            sample("old", "codex", "needs_input", 2, r"E:\proj\one", "one", &t2),
            sample(
                "new",
                "codex",
                "needs_input",
                2,
                r"E:\proj\one\",
                "one",
                &t1,
            ),
            sample("other", "zcode", "completed", 1, r"E:\proj\two", "two", &t1),
        ];
        let out = filter_records(
            records,
            &HistoryFilter {
                agent: Some("CODEX"),
                project: Some("E:/proj/one"),
                level: Some(2),
                keyword: Some("TITLE-"),
                days: Some(1),
            },
            now,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "new");
    }

    #[test]
    fn normalize_project_key_preserves_roots() {
        assert_eq!(normalize_project_key("/"), "/");
        assert_eq!(normalize_project_key(r"C:\"), "c:/");
        assert_eq!(normalize_project_key(r"E:\work\demo\\"), "e:/work/demo");
        assert_eq!(normalize_project_key("   "), "");
    }

    #[test]
    fn render_markdown_digest_covers_five_languages_escaping_and_cap() {
        let now = fixed_now();
        let empty = render_markdown_digest(&[], 7, now, Lang::En);
        assert!(empty.contains("# AgentBell Reminder Digest"));
        assert!(empty.contains("No reminders recorded"));

        let mut records = Vec::new();
        for i in 0..23 {
            let ts = (now - Duration::minutes(i as i64)).to_rfc3339();
            let mut rec = sample(
                &format!("p{i}"),
                "codex",
                if i % 3 == 0 {
                    "needs_input"
                } else {
                    "completed"
                },
                if i % 3 == 0 { 2 } else { 1 },
                r"E:\work\pipe",
                "pipe|proj",
                &ts,
            );
            rec.title = format!("Task|{i}\nline");
            rec.message = format!("Detail|{i}");
            records.push(rec);
        }
        records.push(sample("np", "zcode", "error", 3, "", "", &now.to_rfc3339()));

        let md_en = render_markdown_digest(&records, 7, now, Lang::En);
        assert!(md_en.contains("pipe\\|proj (23)"));
        assert!(md_en.contains("Task\\|0 line"));
        assert!(md_en.contains("+3 older entries omitted."));
        assert!(md_en.contains("### No project (1)"));

        for lang in Lang::all() {
            let md = render_markdown_digest(&records, 7, now, lang);
            assert!(md.starts_with("# "));
            assert!(md.contains("| --- | --- |"));
            assert!(!md.contains("pipe|proj"));
        }
    }

    #[test]
    fn csv_export_neutralizes_formulas_and_integrity_counts_corrupt_lines() {
        assert_eq!(csv_field("=cmd()"), "'=cmd()");
        assert_eq!(csv_field("+1"), "'+1");
        assert_eq!(csv_field("a,\"b\""), "\"a,\"\"b\"\"\"");

        let now = fixed_now();
        let mut r = sample(
            "c1",
            "codex",
            "completed",
            1,
            r"E:\work\demo",
            "未命名项目",
            &now.to_rfc3339(),
        );
        r.title = "=HYPERLINK(\"x\")".into();
        r.message = "ok, done".into();
        r.duplicates = 0;

        for lang in Lang::all() {
            let csv = render_history_csv(std::slice::from_ref(&r), lang);
            assert!(csv.starts_with('\u{feff}'));
            assert!(csv.contains("\"'=HYPERLINK(\"\"x\"\")\""));
            assert!(csv.contains("\"ok, done\""));
            assert!(csv.contains(",1,"));
        }

        let dir =
            std::env::temp_dir().join(format!("agentbell-integrity-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!inspect_history_integrity(&dir.join("missing.jsonl")).exists);

        let file = dir.join("reminders.jsonl");
        let good = serde_json::to_string(&r).unwrap();
        std::fs::write(&file, format!("{good}\n\n{{broken\n{good}\n")).unwrap();
        let res = inspect_history_integrity(&file);
        assert!(res.exists);
        assert_eq!(res.valid_records, 2);
        assert_eq!(res.invalid_lines, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn repair_history_file_handles_missing_clean_dry_run_and_apply() {
        let now = fixed_now();
        let dir = std::env::temp_dir().join(format!("agentbell-repair-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("missing.jsonl");
        assert_eq!(
            repair_history_file(&missing, Some(7), now, true).unwrap(),
            HistoryRepairPlan::default()
        );

        let clean = dir.join("clean.jsonl");
        let recent = serde_json::to_string(&sample(
            "r1",
            "codex",
            "completed",
            1,
            r"E:\work\demo",
            "demo",
            &(now - Duration::days(1)).to_rfc3339(),
        ))
        .unwrap();
        std::fs::write(&clean, format!("{recent}\n")).unwrap();
        let clean_plan = repair_history_file(&clean, Some(7), now, true).unwrap();
        assert_eq!(
            clean_plan,
            HistoryRepairPlan {
                exists: true,
                kept_records: 1,
                corrupt_removed: 0,
                expired_removed: 0,
                empty_removed: 0,
                backed_up: false,
            }
        );
        assert!(!dir.join("clean.jsonl.bak").exists());

        let dirty = dir.join("reminders.jsonl");
        let old = serde_json::to_string(&sample(
            "old",
            "codex",
            "completed",
            1,
            r"E:\work\demo",
            "demo",
            &(now - Duration::days(10)).to_rfc3339(),
        ))
        .unwrap();
        let raw_dirty = format!("{recent}\n\n{{broken\n{old}\n");
        std::fs::write(&dirty, &raw_dirty).unwrap();

        let preview = repair_history_file(&dirty, Some(7), now, false).unwrap();
        assert_eq!(
            preview,
            HistoryRepairPlan {
                exists: true,
                kept_records: 1,
                corrupt_removed: 1,
                expired_removed: 1,
                empty_removed: 1,
                backed_up: false,
            }
        );
        assert_eq!(std::fs::read_to_string(&dirty).unwrap(), raw_dirty);
        assert!(!dir.join("reminders.jsonl.bak").exists());

        let applied = repair_history_file(&dirty, Some(7), now, true).unwrap();
        assert_eq!(
            applied,
            HistoryRepairPlan {
                exists: true,
                kept_records: 1,
                corrupt_removed: 1,
                expired_removed: 1,
                empty_removed: 1,
                backed_up: true,
            }
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("reminders.jsonl.bak")).unwrap(),
            raw_dirty
        );
        assert_eq!(
            std::fs::read_to_string(&dirty).unwrap(),
            format!("{recent}\n")
        );

        let recheck = repair_history_file(&dirty, Some(7), now, false).unwrap();
        assert_eq!(recheck.kept_records, 1);
        assert_eq!(recheck.corrupt_removed, 0);
        assert_eq!(recheck.expired_removed, 0);
        assert_eq!(recheck.empty_removed, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_bounded_lossy_handles_missing_truncation_and_bad_utf8() {
        let dir = std::env::temp_dir().join(format!("agentbell-bounded-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(read_bounded_lossy(&dir.join("missing.txt"), 64).is_none());

        let path = dir.join("sample.txt");
        let raw = b"ok\xff\xfe0123456789";
        std::fs::write(&path, raw).unwrap();
        let full = read_bounded_lossy(&path, 64).unwrap();
        assert!(full.starts_with("ok"));
        assert!(full.contains("0123456789"));
        assert!(full.contains('\u{fffd}'));

        let clipped = read_bounded_lossy(&path, 6).unwrap();
        assert_eq!(clipped.len(), "ok\u{fffd}\u{fffd}01".len());
        assert!(clipped.ends_with("01"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn repair_history_file_rejects_oversized_without_modifying_file() {
        let dir =
            std::env::temp_dir().join(format!("agentbell-repair-limit-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("reminders.jsonl");
        let raw = "x".repeat(128);
        std::fs::write(&path, &raw).unwrap();
        let now = Local::now();

        let err = repair_history_file_with_limit(&path, None, now, true, 64).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        assert!(!dir.join("reminders.jsonl.bak").exists());

        let exact = repair_history_file_with_limit(&path, None, now, false, 128).unwrap();
        assert!(exact.exists);
        assert_eq!(exact.corrupt_removed, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filter_records_matches_mixed_case_project_name() {
        let now = Local::now();
        let records = vec![
            sample(
                "p1",
                "codex",
                "completed",
                1,
                "/work/agentbell",
                "agentbell",
                &now.to_rfc3339(),
            ),
            sample(
                "p2",
                "codex",
                "completed",
                1,
                "/work/other",
                "other",
                &now.to_rfc3339(),
            ),
        ];
        let matched = filter_records(
            records,
            &HistoryFilter {
                project: Some("AgEnT"),
                ..Default::default()
            },
            now,
        );
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].id, "p1");
    }

    #[test]
    fn mixed_case_agent_and_event_normalize_across_stats_digest_and_csv() {
        let now = fixed_now();
        let ts = now.to_rfc3339();
        let records = vec![
            sample("m1", " Codex ", " Completed ", 1, r"E:\work\a", "a", &ts),
            sample("m2", "codex", "ERROR", 3, r"E:\work\a", "a", &ts),
            sample("m3", "   ", "Needs_Input", 2, r"E:\work\b", "b", &ts),
        ];

        let stats = compute_activity_stats(&records, 7, now);
        assert_eq!(stats.total, 3);
        assert_eq!(stats.by_level.completed, 1);
        assert_eq!(stats.by_level.error, 1);
        assert_eq!(stats.by_level.needs_input, 1);
        assert_eq!(stats.top_agents.len(), 2);
        assert_eq!(stats.top_agents[0].agent, "codex");
        assert_eq!(stats.top_agents[0].count, 2);
        assert_eq!(stats.top_agents[1].agent, "generic");
        assert_eq!(stats.top_agents[1].count, 1);

        let md = render_markdown_digest(&records, 7, now, Lang::En);
        assert!(md.contains("| Codex | 2 |"), "{md}");
        assert!(md.contains("| Generic | 1 |"), "{md}");
        assert!(md.contains("[Codex · Completed]"), "{md}");
        assert!(md.contains("[Codex · Error]"), "{md}");
        assert!(md.contains("[Generic · Needs input]"), "{md}");
        assert!(!md.contains("智能体"), "{md}");

        let csv = render_history_csv(&records, Lang::En);
        assert!(csv.contains(",Codex,Completed,"), "{csv}");
        assert!(csv.contains(",Codex,Error,"), "{csv}");
        assert!(csv.contains(",Generic,Needs input,"), "{csv}");
    }
}
