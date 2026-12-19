//! 共享提醒历史读取、筛选与活跃度统计（桌面端概览与命令行 `history` / `stats` 共用）。

use chrono::{DateTime, Duration, Local, NaiveDate, Timelike};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

const MAX_HISTORY_READ_BYTES: u64 = 64 * 1024 * 1024;
const TOP_LIMIT: usize = 5;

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

/// 有上限地读取 `reminders.jsonl`：跳过空行与损坏行，按文件写入顺序（旧→新）返回。
pub fn read_history_records(path: &Path) -> Vec<HistoryRecord> {
    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut buf = Vec::new();
    if file
        .take(MAX_HISTORY_READ_BYTES)
        .read_to_end(&mut buf)
        .is_err()
    {
        return Vec::new();
    }
    let raw = String::from_utf8_lossy(&buf);
    raw.lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<HistoryRecord>(line).ok())
        .collect()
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
        if let Some(key) = &project_key {
            let rec_key = normalize_project_key(&r.cwd);
            let name_match = !r.project.is_empty() && r.project.to_lowercase().contains(key);
            if rec_key != *key && !name_match {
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
        match record.event.as_str() {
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

        let agent_id = if record.agent.trim().is_empty() {
            "generic".to_string()
        } else {
            record.agent.trim().to_string()
        };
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
}
