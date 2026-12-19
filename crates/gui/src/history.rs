//! 提醒历史留底（4.6 第一步）：提醒入账时同步追加写一份本机历史文件，
//! 与现有诊断流水账（logs/gui.log）分开存放。
//!
//! 文件为「每行一条完整提醒记录」（每行一段可独立解析的数据，行首即该条提醒
//! 的发生时间，行内带助手标识），按写入顺序即时间序，方便事后按时间、按助手
//! 筛选；也保留了点开条目回到对应对话所需的全部落点信息（handoff 四档）。
//! 保留天数（本次任务 1）：过期条目由 `prune_expired` 按发生时间清理，
//! 程序启动与每天首次入账时各跑一次；开关关掉则不再新增留底，已有文件不动。

use crate::state::Reminder;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

/// 历史回看一次最多展示的条目数：取文件里最新的这些，更早的仍留在文件里。
const HISTORY_VIEW_MAX: usize = 200;

/// 历史留底文件的落盘位置：数据目录下 history/reminders.jsonl，
/// 与诊断流水账（logs/gui.log）分开。
pub fn history_file() -> std::path::PathBuf {
    agentbell_core::paths::history_dir().join("reminders.jsonl")
}

/// 同一进程内的写锁：提醒入账可能从多个通信通道并发到达（实时管道、启动补发），
/// 追加写入必须整行完成，否则半行会把文件弄脏、后续读取解析不出来。
static WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn write_lock() -> &'static Mutex<()> {
    WRITE_LOCK.get_or_init(|| Mutex::new(()))
}

/// 把一条提醒追加写进指定的历史文件（整行一条记录）。
/// 目录不存在则顺手创建；写不进就静默放弃，绝不影响提醒本身。
pub fn append_to(path: &Path, reminder: &Reminder) {
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    let Ok(line) = serde_json::to_string(reminder) else {
        return;
    };
    let _guard = write_lock().lock().unwrap_or_else(|e| e.into_inner());
    if matches!(std::fs::symlink_metadata(path), Ok(meta) if !meta.file_type().is_file()) {
        return;
    }
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        if let Err(err) = writeln!(file, "{line}") {
            crate::pipe::log(&format!("history append failed: {err}"));
        }
    }
}

/// 清空留底文件内容（第 4 波「一键清空历史」）：整份清掉历史条目，返回
/// 清掉的条数。与追加写、按天清理共用同一把进程内写锁，清空期间到达的
/// 新提醒不会被写花；文件不存在或没有条目时返回 0，不做无谓的改写。
/// 只清内容不删文件：后续追加照常落回同一份文件，回看视图立即变空。
pub fn clear_file(path: &Path) -> usize {
    clear_file_with_limit(path, agentbell_core::history_stats::MAX_HISTORY_READ_BYTES)
}

fn clear_file_with_limit(path: &Path, max_read_bytes: u64) -> usize {
    let _guard = write_lock().lock().unwrap_or_else(|e| e.into_inner());
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.file_type().is_file() || meta.len() == 0 {
        return 0;
    }
    if meta.len() > max_read_bytes {
        // 超大留底直接原子清空，避免先整份读入内存。
        return match agentbell_core::util::atomic_write(path, b"") {
            Ok(()) => {
                crate::pipe::log("history cleared oversized file");
                1
            }
            Err(err) => {
                crate::pipe::log(&format!("history clear failed: {err}"));
                0
            }
        };
    }
    let Some(raw) = agentbell_core::history_stats::read_bounded_lossy(path, max_read_bytes) else {
        return 0;
    };
    let count = raw.lines().filter(|line| !line.trim().is_empty()).count();
    if count > 0 || !raw.is_empty() {
        if let Err(err) = agentbell_core::util::atomic_write(path, b"") {
            crate::pipe::log(&format!("history clear failed: {err}"));
            return 0;
        }
    }
    count
}

/// 读出历史条目，最新的排在前面。损坏的行跳过，不中断整个视图；
/// 最多取文件里最新的 [`HISTORY_VIEW_MAX`] 条。
pub fn entries_from(path: &Path) -> Vec<Reminder> {
    let Some(raw) = agentbell_core::history_stats::read_bounded_lossy(
        path,
        agentbell_core::history_stats::MAX_HISTORY_READ_BYTES,
    ) else {
        return Vec::new();
    };
    let mut items: Vec<Reminder> = raw
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    items.reverse();
    items.truncate(HISTORY_VIEW_MAX);
    items
}

/// 读出全量历史条目（第 8 波 history-export 导出留档用）：不受回看窗口
/// [`HISTORY_VIEW_MAX`] 的 200 条上限约束，文件里能解析的条目全部返回，
/// 按文件写入序（旧→新）排列；坏行跳过，文件不存在返回空列表。
pub fn all_entries(path: &Path) -> Vec<Reminder> {
    let Some(raw) = agentbell_core::history_stats::read_bounded_lossy(
        path,
        agentbell_core::history_stats::MAX_HISTORY_READ_BYTES,
    ) else {
        return Vec::new();
    };
    raw.lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// 按 id 找回一条历史记录（历史回看里点击条目回到对应对话时用）。
pub fn find_in(path: &Path, id: &str) -> Option<Reminder> {
    if id.is_empty() {
        return None;
    }
    let raw = agentbell_core::history_stats::read_bounded_lossy(
        path,
        agentbell_core::history_stats::MAX_HISTORY_READ_BYTES,
    )?;
    raw.lines()
        .rev()
        .filter(|line| !line.trim().is_empty() && line.contains(id))
        .filter_map(|line| serde_json::from_str::<Reminder>(line).ok())
        .find(|reminder| reminder.id == id)
}

/// 留底文件的过期清理（本次任务 1）：按每条记录的发生时间保留最近
/// `keep_days` 天内的条目，更早的整行删掉；发生时间解析不了的行一律保留
/// （探不准时间的条目不误删）。返回清理掉的条数，文件不存在或没东西可清
/// 都返回 0。与追加写共用同一把进程内写锁，清理重写期间不会有半行写入。
pub fn prune_expired(path: &Path, keep_days: u32) -> usize {
    // 先加写锁再读取，防止清理窗口期间并发追加的新记录被旧快照覆盖丢失。
    let _guard = write_lock().lock().unwrap_or_else(|e| e.into_inner());
    if !matches!(std::fs::symlink_metadata(path), Ok(meta) if meta.file_type().is_file()) {
        return 0;
    }
    let Some(raw) = agentbell_core::history_stats::read_bounded_lossy(
        path,
        agentbell_core::history_stats::MAX_HISTORY_READ_BYTES,
    ) else {
        return 0;
    };
    let cutoff = chrono::Local::now() - chrono::Duration::days(keep_days as i64);
    let (kept, removed) = split_expired(raw.lines(), cutoff);
    if removed == 0 {
        return 0;
    }
    let body = if kept.is_empty() {
        String::new()
    } else {
        format!("{}\n", kept.join("\n"))
    };
    if let Err(err) = agentbell_core::util::atomic_write(path, body.as_bytes()) {
        crate::pipe::log(&format!("history prune failed: {err}"));
        return 0;
    }
    removed
}

/// 在进程内写锁保护下执行历史文件原子修复（去除空行、损坏行及可选的过期记录，改前自动备份为 `.bak`）。
pub fn repair_file(
    path: &Path,
    keep_days: Option<u32>,
) -> Result<agentbell_core::history_stats::HistoryRepairPlan, String> {
    let _guard = write_lock().lock().unwrap_or_else(|e| e.into_inner());
    agentbell_core::history_stats::repair_history_file(path, keep_days, chrono::Local::now(), true)
        .map_err(|e| e.to_string())
}

/// 清理判定（纯逻辑，供自动检查）：把留底文件按行拆开，返回
/// （保留的行, 清理掉的条数）。行内发生时间在截止时刻之后的保留；
/// 解析不了时间（含坏行、缺字段）的一律保留不误删。
fn split_expired<'a, I>(lines: I, cutoff: chrono::DateTime<chrono::Local>) -> (Vec<&'a str>, usize)
where
    I: Iterator<Item = &'a str>,
{
    let mut kept = Vec::new();
    let mut removed = 0usize;
    for line in lines {
        let expired = !line.trim().is_empty()
            && serde_json::from_str::<serde_json::Value>(line)
                .ok()
                .and_then(|v| {
                    v.get("occurred_at")
                        .and_then(|v| v.as_str())
                        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                })
                .map(|at| at.with_timezone(&chrono::Local) < cutoff)
                .unwrap_or(false);
        if expired {
            removed += 1;
        } else {
            kept.push(line);
        }
    }
    (kept, removed)
}

/// 把单个字段写进表格 CSV 前的转义（第 8 波 history-export，纯逻辑）：
/// 1. 防公式误解析：以 = + - @ 或制表符/回车开头的字段会被表格软件当成
///    公式执行（=cmd() 这类内容有实际风险），前置单引号让它按纯文本展示；
/// 2. 含逗号、引号或换行的字段整体用引号包裹，字段内部的引号翻倍，
///    保证一列就是一列、不会被内容里的逗号拆散。
pub(crate) fn csv_field(raw: &str) -> String {
    agentbell_core::history_stats::csv_field(raw)
}

/// 留底发生时间的表格显示形态：RFC3339 原始写法转成本地「年-月-日 时:分:秒」，
/// 解析不了的原样保留（坏时间不弄丢记录）。
fn occurred_display(at: &str) -> String {
    agentbell_core::history_stats::occurred_display(at)
}

/// 把全量留底整理成表格 CSV 内容（第 8 波 history-export）：首行表头，
/// 每条留底一行、按传入顺序（all_entries 给出的是旧→新）；文件以 UTF-8 的
/// BOM 标记开头，Excel 直接双击打开中文不乱码。逐行换行结尾统一。
/// 第 2 波：表头与行内的事件标签、占位助手名（通用/智能体）、占位项目名
/// （本机/未命名项目）按传入语言现场翻译；真实项目目录名、真实对话标题与
/// 外部原文（说明、工作目录路径）绝不机翻。
pub fn history_csv(entries: &[Reminder], lang: agentbell_core::i18n::Lang) -> String {
    use agentbell_core::i18n::{
        t, translate_agent_name, translate_event_label, translate_project, translate_title, Key,
    };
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
    for entry in entries {
        let cells = [
            occurred_display(&entry.occurred_at),
            translate_agent_name(lang, &entry.agent_name),
            translate_event_label(lang, &entry.event_label),
            translate_title(lang, &entry.title),
            translate_project(lang, &entry.project)
                .unwrap_or(&entry.project)
                .to_string(),
            entry.message.clone(),
            entry.duplicates.to_string(),
            entry.cwd.clone(),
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

/// 把全量留底整理成 JSON 数组（第 8 波 history-export）：逐行留底的原始
/// 记录原样进数组，方便搬去别的工具或与导出文件比对。
pub fn history_json(entries: &[Reminder]) -> String {
    serde_json::to_string_pretty(entries).unwrap_or_else(|_| "[]".to_string())
}

/// 历史留底里出现过的助手标识（3.4 专属提示音 / 2.7 按助手开关的
/// 「接入过的助手」判定口径）：留底文件只增不删，扫全量收集去重即可，
/// 装过但还没发来过事件的助手不出现，发出过事件的助手永远在列。
/// 只认已登记的助手标识（名称对照见 core 的 agent_display_name），
/// MCP 自报的杂散标识不进设置页清单；按已知名单顺序返回，行序稳定。
pub fn agents_seen(path: &Path) -> Vec<String> {
    let Some(raw) = agentbell_core::history_stats::read_bounded_lossy(
        path,
        agentbell_core::history_stats::MAX_HISTORY_READ_BYTES,
    ) else {
        return Vec::new();
    };
    let known = agentbell_core::event::known_agent_ids();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for line in raw.lines().filter(|line| !line.trim().is_empty()) {
        // 逐行按宽松结构取 agent 字段：半行脏数据、字段缺失都跳过，不中断扫描。
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let Some(agent) = value.get("agent").and_then(|v| v.as_str()) else {
            continue;
        };
        let norm = agent.trim().to_ascii_lowercase();
        if known.contains(&norm.as_str()) {
            seen.insert(norm);
        }
    }
    known
        .iter()
        .filter(|id| seen.contains(**id))
        .map(|id| (*id).to_string())
        .collect()
}

/// 历史条目集合里出现过的助手标识（agents_seen 的内存版）：主界面「按助手
/// 与项目」汇总用——判定口径与文件版完全一致，只认已登记的助手标识，
/// 按已知名单顺序返回。
pub fn agents_seen_in(entries: &[Reminder]) -> Vec<String> {
    let known = agentbell_core::event::known_agent_ids();
    known
        .iter()
        .filter(|id| {
            entries
                .iter()
                .any(|r| r.agent.trim().eq_ignore_ascii_case(id))
        })
        .map(|id| (*id).to_string())
        .collect()
}

/// 历史留底里出现过的项目目录（第 1 波「按项目目录屏蔽」的快捷开关数据源）：
/// 收集所有非空 cwd，按文件中出现顺序首次出现即收录。去重按归一化后的写法
/// （settings::normalize_dir_path——统一大小写、斜杠方向与尾斜杠）判定，
/// 同一目录的不同写法只出一行，展示保留首次出现的原样写法。坏行与缺 cwd
/// 的行跳过，不中断扫描。
pub fn projects_seen(path: &Path) -> Vec<String> {
    let Some(raw) = agentbell_core::history_stats::read_bounded_lossy(
        path,
        agentbell_core::history_stats::MAX_HISTORY_READ_BYTES,
    ) else {
        return Vec::new();
    };
    let mut seen: Vec<String> = Vec::new();
    let mut seen_norms: std::collections::HashSet<String> = std::collections::HashSet::new();
    for line in raw.lines().filter(|line| !line.trim().is_empty()) {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let Some(cwd) = value.get("cwd").and_then(|v| v.as_str()) else {
            continue;
        };
        let cwd = cwd.trim();
        let norm = crate::settings::normalize_dir_path(cwd);
        if !norm.is_empty() && seen_norms.insert(norm) {
            seen.push(cwd.to_string());
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Reminder;

    /// 在临时目录里造一个历史文件，测试不污染真实数据目录。
    fn temp_file(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "agentbell-history-module-{tag}-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("reminders.jsonl")
    }

    fn reminder(id: &str, agent: &str, at: &str) -> Reminder {
        Reminder {
            id: id.into(),
            agent: agent.into(),
            agent_name: "WorkBuddy".into(),
            event: "needs_input".into(),
            event_label: "待处理".into(),
            level: 2,
            title: "留底验收".into(),
            project: "测试项目".into(),
            session_id: "hist-session".into(),
            session_short: "hist".into(),
            cwd: r"E:\Work".into(),
            handoff: "session".into(),
            message: String::new(),
            occurred_at: at.into(),
            duplicates: 1,
            transient: false,
            tool_confirm: None,
            privacy_masked: None,
        }
    }

    #[test]
    fn append_entries_and_find_roundtrip() {
        let path = temp_file("roundtrip");

        append_to(
            &path,
            &reminder("h-1", "workbuddy", "2026-11-28T10:00:00+08:00"),
        );
        append_to(
            &path,
            &reminder("h-2", "zcode", "2026-11-28T11:00:00+08:00"),
        );

        // 每条占一行，行内带时间戳与助手标识，方便按时间、按助手筛选。
        let raw = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = raw.lines().collect();
        assert_eq!(lines.len(), 2, "一条提醒占一行");
        assert!(lines[0].contains("2026-11-28T10:00:00"));
        assert!(lines[0].contains(r#""agent":"workbuddy""#));
        assert!(lines[1].contains(r#""agent":"zcode""#));

        // 回看顺序：最新的在前。
        let entries = entries_from(&path);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, "h-2");
        assert_eq!(entries[1].id, "h-1");

        // 按 id 找回，落点信息完整保留（点击条目回到对应对话用）。
        let found = find_in(&path, "h-1").unwrap();
        assert_eq!(found.session_id, "hist-session");
        assert_eq!(found.handoff, "session");
        assert!(find_in(&path, "no-such-id").is_none());

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn corrupted_lines_are_skipped_and_view_is_capped() {
        let path = temp_file("corrupt");

        append_to(
            &path,
            &reminder("h-1", "workbuddy", "2026-11-28T10:00:00+08:00"),
        );
        // 混进半行脏数据（模拟异常中断），不弄坏整个视图。
        {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            let _ = writeln!(file, "{{broken half line");
        }
        append_to(
            &path,
            &reminder("h-2", "zcode", "2026-11-28T11:00:00+08:00"),
        );

        let entries = entries_from(&path);
        assert_eq!(entries.len(), 2, "脏行应被跳过");
        assert_eq!(entries[0].id, "h-2");

        // 回看只取最新 200 条：多出来的旧条目留在文件里，不进视图。
        for i in 0..HISTORY_VIEW_MAX {
            append_to(
                &path,
                &reminder(
                    &format!("h-old-{i}"),
                    "workbuddy",
                    "2026-11-28T09:00:00+08:00",
                ),
            );
        }
        let entries = entries_from(&path);
        assert_eq!(entries.len(), HISTORY_VIEW_MAX);
        assert_eq!(entries[0].id, "h-old-199", "最新写入的排在最前");
        assert_eq!(entries[HISTORY_VIEW_MAX - 1].id, "h-old-0");
        assert!(
            find_in(&path, "h-1").is_some(),
            "视图外的旧条目仍在文件里，按 id 找得回"
        );

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn missing_file_means_empty_history() {
        let path = temp_file("missing");
        std::fs::remove_file(&path).ok();
        assert!(entries_from(&path).is_empty());
        assert!(find_in(&path, "h-1").is_none());
        // 文件不存在时追加要能自己建目录建文件。
        append_to(
            &path,
            &reminder("h-new", "workbuddy", "2026-11-28T12:00:00+08:00"),
        );
        assert_eq!(entries_from(&path).len(), 1);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    // ---------------- 接入过的助手（3.4 / 2.7） ----------------

    #[test]
    fn agents_seen_collects_known_ids_in_canonical_order() {
        let path = temp_file("seen");

        append_to(
            &path,
            &reminder("h-1", "workbuddy", "2026-11-28T10:00:00+08:00"),
        );
        append_to(
            &path,
            &reminder("h-2", "zcode", "2026-11-28T11:00:00+08:00"),
        );
        // MCP 自报的杂散标识：显示名是兜底的「智能体」，不进清单。
        append_to(
            &path,
            &reminder("h-3", "mybot", "2026-11-28T11:30:00+08:00"),
        );
        // 重复出现只算一次。
        append_to(
            &path,
            &reminder("h-4", "workbuddy", "2026-11-28T12:00:00+08:00"),
        );

        let seen = agents_seen(&path);
        assert_eq!(
            seen,
            vec!["zcode".to_string(), "workbuddy".to_string()],
            "按已知名单顺序返回，杂散标识被排除"
        );

        // 混进脏行与缺 agent 字段的行也不中断扫描。
        {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            let _ = writeln!(file, "{{broken half line");
            let _ = writeln!(file, r#"{{"id":"h-5"}}"#);
        }
        append_to(
            &path,
            &reminder("h-6", "codex", "2026-11-28T13:00:00+08:00"),
        );
        let seen = agents_seen(&path);
        assert_eq!(
            seen,
            vec![
                "zcode".to_string(),
                "codex".to_string(),
                "workbuddy".to_string()
            ]
        );

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn agents_seen_missing_file_means_no_agents() {
        let path = temp_file("seen-missing");
        std::fs::remove_file(&path).ok();
        assert!(agents_seen(&path).is_empty());
    }

    // ---------------- 出现过的项目目录（第 1 波按项目目录屏蔽） ----------------

    /// projects_seen 按出现顺序收集非空 cwd；同一目录的不同写法（大小写、
    /// 斜杠方向、尾斜杠）按归一化判定只算一个，展示保留首次出现的写法；
    /// 坏行、缺 cwd、空 cwd 的行跳过；文件不存在返回空列表。
    #[test]
    fn projects_seen_collects_deduped_nonempty_cwds() {
        let path = temp_file("projects-seen");

        // 直接追加宽松 JSON 行：覆盖不同写法、空 cwd、坏行与缺字段行。
        {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .unwrap();
            writeln!(file, r#"{{"id":"p-1","cwd":"E:\\ProjA"}}"#).unwrap();
            writeln!(file, r#"{{"id":"p-2","cwd":"e:/proja/"}}"#).unwrap();
            writeln!(file, r#"{{"id":"p-3","cwd":"D:\\proj-b"}}"#).unwrap();
            writeln!(file, r#"{{"id":"p-4","cwd":""}}"#).unwrap();
            writeln!(file, "{{broken half line").unwrap();
            writeln!(file, r#"{{"id":"p-5"}}"#).unwrap();
            writeln!(file, r#"{{"id":"p-6","cwd":"E:\\ProjA"}}"#).unwrap();
        }

        let seen = projects_seen(&path);
        assert_eq!(seen.len(), 2, "同目录不同写法只算一个，空 cwd 与坏行跳过");
        assert_eq!(seen[0], r"E:\ProjA", "保留首次出现的写法");
        assert_eq!(seen[1], r"D:\proj-b", "按文件中出现顺序返回");

        std::fs::remove_file(&path).ok();
        assert!(projects_seen(&path).is_empty(), "文件不存在返回空列表");

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    // ---------------- 保留天数清理（本次任务 1） ----------------

    /// 清理判定纯逻辑：截止时刻之后的条目保留，更早的清理掉；
    /// 坏行、缺发生时间的行一律保留不误删；行序保持原样。
    #[test]
    fn split_expired_keeps_recent_and_undated_lines() {
        let now = chrono::Local::now();
        let at = |secs: i64| (now + chrono::Duration::seconds(secs)).to_rfc3339();
        let fresh = serde_json::to_string(&reminder("fresh", "workbuddy", &at(0))).unwrap();
        let old =
            serde_json::to_string(&reminder("old", "workbuddy", &at(-10 * 24 * 3600))).unwrap();

        let cutoff = now - chrono::Duration::days(7);
        let (kept, removed) = split_expired(
            [fresh.as_str(), old.as_str(), "{broken"].into_iter(),
            cutoff,
        );
        assert_eq!(removed, 1, "只清理超过保留期的那一条");
        assert_eq!(
            kept,
            vec![fresh.as_str(), "{broken"],
            "保留期内与坏行都留下，行序不变"
        );

        // 缺 occurred_at 字段的行按「探不准」处理，不误删。
        let (kept, removed) = split_expired([r#"{\"id\":\"no-time\"}"#].into_iter(), cutoff);
        assert_eq!(removed, 0);
        assert_eq!(kept.len(), 1);
    }

    /// prune_expired 端到端：过期条目从文件里删掉，留期内的与坏行原样保留，
    /// 文件里还能按 id 找回保留的条目；没有过期条目时不重写文件（返回 0）。
    #[test]
    fn prune_expired_removes_only_old_entries() {
        let path = temp_file("prune");
        let now = chrono::Local::now();
        let at = |secs: i64| (now + chrono::Duration::seconds(secs)).to_rfc3339();
        append_to(&path, &reminder("keep-a", "workbuddy", &at(0)));
        append_to(
            &path,
            &reminder("drop-old", "workbuddy", &at(-10 * 24 * 3600)),
        );
        append_to(&path, &reminder("keep-b", "zcode", &at(-60)));
        {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            let _ = writeln!(file, "{{broken half line");
        }

        let removed = prune_expired(&path, 7);
        assert_eq!(removed, 1, "只清掉超期的那条");

        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("keep-a") && raw.contains("keep-b"));
        assert!(!raw.contains("drop-old"), "过期条目应从文件里消失");
        assert!(raw.contains("{broken half line"), "坏行原样保留");
        assert!(find_in(&path, "keep-b").is_some(), "保留条目仍能按 id 找回");

        // 没有过期条目：返回 0，不重写文件。
        assert_eq!(prune_expired(&path, 7), 0);
        // 文件不存在：返回 0，不报错。
        let missing = temp_file("prune-missing");
        std::fs::remove_file(&missing).ok();
        assert_eq!(prune_expired(&missing, 7), 0);

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let _ = std::fs::remove_dir_all(missing.parent().unwrap());
    }

    // ---------------- 一键清空历史（第 4 波 history-clear） ----------------

    /// clear_file 端到端：清空返回条数、回看视图立即变空；坏行也一并清掉；
    /// 清空后同一份文件还能照常追加新提醒；文件不存在或已是空的返回 0。
    #[test]
    fn clear_file_empties_history_and_stays_appendable() {
        let path = temp_file("clear");

        append_to(
            &path,
            &reminder("c-1", "workbuddy", "2026-11-28T10:00:00+08:00"),
        );
        append_to(
            &path,
            &reminder("c-2", "zcode", "2026-11-28T11:00:00+08:00"),
        );
        {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            let _ = writeln!(file, "{{broken half line");
        }

        let cleared = clear_file(&path);
        assert_eq!(cleared, 3, "两条正常留底与一条坏行都计入清理数");
        assert!(entries_from(&path).is_empty(), "清空后回看应为空");
        assert!(find_in(&path, "c-1").is_none(), "清空后按 id 找不回旧条目");
        // 只清内容不删文件：后续追加照常落回同一份文件。
        append_to(
            &path,
            &reminder("c-3", "codex", "2026-11-28T12:00:00+08:00"),
        );
        let entries = entries_from(&path);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "c-3");

        // 再清一次：清掉刚追加的那条。
        assert_eq!(clear_file(&path), 1);
        // 已是空文件：再清返回 0，不再改写。
        assert_eq!(clear_file(&path), 0);

        // 文件不存在：返回 0，不报错。
        let missing = temp_file("clear-missing");
        std::fs::remove_file(&missing).ok();
        assert_eq!(clear_file(&missing), 0);

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let _ = std::fs::remove_dir_all(missing.parent().unwrap());
    }

    // ---------------- 导出历史记录（第 8 波 history-export） ----------------

    /// all_entries 全量读取：超过回看窗口 200 条上限的旧条目也全部返回，
    /// 按文件写入序（旧→新）排列；坏行跳过；文件不存在返回空列表。
    #[test]
    fn all_entries_returns_full_history_in_file_order() {
        let path = temp_file("all");
        // 追加 2 条「新」记录，再补 HISTORY_VIEW_MAX 条更早写入的旧记录：
        // 总量超过回看上限，全量读取必须一条不少。
        append_to(
            &path,
            &reminder("new-1", "workbuddy", "2026-11-28T10:00:00+08:00"),
        );
        append_to(
            &path,
            &reminder("new-2", "zcode", "2026-11-28T11:00:00+08:00"),
        );
        for i in 0..HISTORY_VIEW_MAX {
            append_to(
                &path,
                &reminder(
                    &format!("old-{i}"),
                    "workbuddy",
                    "2026-11-28T09:00:00+08:00",
                ),
            );
        }
        {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            let _ = writeln!(file, "{{broken half line");
        }

        let entries = all_entries(&path);
        assert_eq!(
            entries.len(),
            HISTORY_VIEW_MAX + 2,
            "全量导出不受回看 200 条上限约束，坏行跳过"
        );
        assert_eq!(entries[0].id, "new-1", "按文件写入序（旧→新）返回");
        assert_eq!(entries[1].id, "new-2");
        assert_eq!(
            entries.last().unwrap().id,
            format!("old-{}", HISTORY_VIEW_MAX - 1)
        );

        // 回看窗口照旧只取最新 200 条：两条导出口径互不干扰。
        assert_eq!(entries_from(&path).len(), HISTORY_VIEW_MAX);

        std::fs::remove_file(&path).ok();
        assert!(all_entries(&path).is_empty(), "文件不存在返回空列表");

        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// csv_field 转义：普通字段原样；= + - @ 与制表符开头前置单引号防公式
    /// 误解析；含逗号/引号/换行整体包裹、内部引号翻倍；两类叠加时先防公式
    /// 再包裹，两层都要生效。
    #[test]
    fn csv_field_escapes_and_neutralizes_formulas() {
        assert_eq!(csv_field("普通说明"), "普通说明");
        assert_eq!(csv_field(""), "");
        // 公式前缀字符：前置单引号，表格软件按文本展示不再执行。制表符与
        // 回车还会让字段被整体包裹，此时单引号紧跟开引号之后——两种形态
        // 都必须能查出「单引号 + 原前缀字符」。
        for prefix in ['=', '+', '-', '@', '\t', '\r'] {
            let raw = format!("{prefix}cmd 字段");
            let escaped = csv_field(&raw);
            let bare = escaped.trim_start_matches('"');
            assert!(
                bare.starts_with('\''),
                "{prefix} 开头应前置单引号，实际 {escaped}"
            );
            assert!(bare.contains(&raw), "原内容不丢失，实际 {escaped}");
        }
        // 防公式前缀在首字符之外不生效：中间的等号无需处理。
        assert_eq!(csv_field("a=b"), "a=b");
        // 含逗号：整体包裹。
        assert_eq!(csv_field("说明,带逗号"), "\"说明,带逗号\"");
        // 含引号：包裹 + 内部引号翻倍。
        assert_eq!(csv_field("他说\"你好\""), "\"他说\"\"你好\"\"\"");
        // 含换行：包裹，一行不会裂成多行。
        assert_eq!(csv_field("第一行\n第二行"), "\"第一行\n第二行\"");
        // 两类叠加：公式前缀与逗号同时出现，先加引号前缀再整体包裹。
        assert_eq!(csv_field("=1+1,危险"), "\"'=1+1,危险\"");
    }

    /// history_csv 端到端：UTF-8 BOM 开头（Excel 双击打开中文不乱码）、
    /// 表头齐全、每条留底一行、发生时间转本地时分秒、坏时间原样保留。
    #[test]
    fn history_csv_starts_with_bom_and_lists_entries() {
        let entries = vec![reminder("e-1", "workbuddy", "2026-11-28T10:00:00+08:00"), {
            let mut r = reminder("e-2", "zcode", "不是时间");
            r.message = "=危险公式, 带逗号".into();
            r.duplicates = 3;
            r
        }];
        let csv = history_csv(&entries, agentbell_core::i18n::Lang::ZhCn);

        // BOM 标记在文件最前，紧跟表头。
        assert!(csv.starts_with('\u{feff}'), "CSV 应以 UTF-8 BOM 开头");
        let lines: Vec<&str> = csv.trim_start_matches('\u{feff}').lines().collect();
        assert_eq!(lines.len(), 3, "表头 + 每条留底一行");
        assert_eq!(
            lines[0],
            "发生时间,助手,类型,标题,项目,说明,重复次数,工作目录"
        );
        assert!(
            lines[1].contains(",WorkBuddy,待处理,留底验收,测试项目,"),
            "助手用展示名、类型与标题按列排开，实际 {}",
            lines[1]
        );
        // 防公式与包裹转义在导出行里生效。
        assert!(
            lines[2].contains("\"'=危险公式, 带逗号\",3"),
            "公式前缀要被中和、逗号不能拆列，实际 {}",
            lines[2]
        );

        // 空历史也能生成（只有 BOM + 表头），交给命令层决定要不要拦下。
        let empty = history_csv(&[], agentbell_core::i18n::Lang::ZhCn);
        let lines: Vec<&str> = empty.trim_start_matches('\u{feff}').lines().collect();
        assert_eq!(lines.len(), 1);
    }

    /// CSV 导出三语（第 2 波）：表头三语逐列对应；行内的事件标签、占位
    /// 助手名与占位项目名按语言现场翻译；真实目录名与外部原文原样保留。
    #[test]
    fn history_csv_has_three_language_variant() {
        use agentbell_core::i18n::Lang;
        let mut entry = reminder("e-i18n", "generic", "2026-11-28T10:00:00+08:00");
        entry.agent_name = "通用".into();
        entry.event_label = "待处理".into();
        entry.title = "留底验收".into();
        entry.project = "本机".into();
        entry.cwd = r"E:\real\project-dir".into();
        for lang in Lang::all() {
            let csv = history_csv(&[entry.clone()], lang);
            let lines: Vec<&str> = csv.trim_start_matches('\u{feff}').lines().collect();
            let header = match lang {
                Lang::ZhCn => "发生时间,助手,类型,标题,项目,说明,重复次数,工作目录",
                Lang::ZhTw => "發生時間,助理,類型,標題,專案,說明,重複次數,工作資料夾",
                Lang::En => "Occurred at,Agent,Type,Title,Project,Message,Duplicates,Working directory",
                Lang::Ja => "発生時刻,エージェント,種類,タイトル,プロジェクト,詳細,重複回数,作業フォルダー",
                Lang::Es => "Fecha y hora,Asistente,Tipo,Título,Proyecto,Mensaje,Repeticiones,Carpeta de trabajo",
            };
            assert_eq!(lines[0], header, "{lang:?} 表头");
            // 行内翻译：标签/占位名换新，真实目录名原样。
            let row = lines[1];
            match lang {
                Lang::ZhCn => {
                    assert!(row.contains(",通用,待处理,"), "{row}");
                    assert!(row.contains(",本机,"), "{row}");
                }
                Lang::ZhTw => {
                    assert!(row.contains(",一般,待處理,"), "{row}");
                    assert!(row.contains(",本機,"), "{row}");
                }
                Lang::En => {
                    assert!(row.contains(",Generic,Needs input,"), "{row}");
                    assert!(row.contains(",This device,"), "{row}");
                }
                Lang::Ja => {
                    assert!(row.contains(",汎用,確認待ち,"), "{row}");
                    assert!(row.contains(",この PC,"), "{row}");
                }
                Lang::Es => {
                    assert!(row.contains(",General,Requiere confirmación,"), "{row}");
                    assert!(row.contains(",Este equipo,"), "{row}");
                }
            }
            assert!(
                row.contains(r"E:\real\project-dir"),
                "真实目录名三语都原样保留：{row}"
            );
            assert!(row.contains(",留底验收,"), "真实标题三语都原样保留：{row}");
        }
    }

    /// 发生时间的显示转换：RFC3339 转「年-月-日 时:分:秒」（与本地时区同一
    /// 口径，避免检查绑死某台机器的时区）；解析不了的原样保留不弄丢记录。
    #[test]
    fn occurred_display_formats_to_local_or_keeps_raw() {
        let t = chrono::DateTime::parse_from_rfc3339("2026-11-28T10:00:00+08:00").unwrap();
        assert_eq!(
            occurred_display("2026-11-28T10:00:00+08:00"),
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        );
        assert_eq!(occurred_display("不是时间"), "不是时间");
        assert_eq!(occurred_display(""), "");
    }

    /// history_json：原始记录原样进数组，解析回来字段逐项一致。
    #[test]
    fn history_json_roundtrips_reminders() {
        let entries = vec![reminder("j-1", "workbuddy", "2026-11-28T10:00:00+08:00"), {
            let mut r = reminder("j-2", "zcode", "2026-11-28T11:00:00+08:00");
            r.message = "说明文本".into();
            r.duplicates = 2;
            r
        }];
        let raw = history_json(&entries);
        let parsed: Vec<Reminder> = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].id, "j-1");
        assert_eq!(parsed[0].occurred_at, "2026-11-28T10:00:00+08:00");
        assert_eq!(parsed[1].message, "说明文本");
        assert_eq!(parsed[1].duplicates, 2);

        assert_eq!(history_json(&[]), "[]");
    }

    #[test]
    fn non_utf8_bytes_do_not_break_history_reads_or_repair() {
        let dir =
            std::env::temp_dir().join(format!("agentbell-hist-utf8-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("reminders.jsonl");
        let mut r = reminder("u-1", "codex", &chrono::Local::now().to_rfc3339());
        r.cwd = r"E:\work\utf8".into();
        let good_line = serde_json::to_string(&r).unwrap();
        let mut raw = Vec::new();
        raw.extend_from_slice(b"\xff\xfe{broken\n\n");
        raw.extend_from_slice(good_line.as_bytes());
        raw.push(b'\n');
        std::fs::write(&path, &raw).unwrap();

        assert_eq!(entries_from(&path).len(), 1);
        assert_eq!(all_entries(&path).len(), 1);
        assert!(find_in(&path, "u-1").is_some());
        assert_eq!(agents_seen(&path), vec!["codex".to_string()]);
        assert_eq!(projects_seen(&path), vec![r"E:\work\utf8".to_string()]);
        assert_eq!(prune_expired(&path, 30), 0);

        let plan = repair_file(&path, Some(30)).unwrap();
        assert_eq!(plan.kept_records, 1);
        assert_eq!(plan.corrupt_removed, 1);
        assert_eq!(plan.empty_removed, 1);
        assert!(plan.backed_up);
        assert!(dir.join("reminders.jsonl.bak").exists());

        assert_eq!(clear_file(&path), 1);
        assert!(all_entries(&path).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clear_file_with_limit_still_clears_oversized_file() {
        let path = temp_file("clear-oversized");
        let dir = path.parent().unwrap().to_path_buf();
        let payload = "x".repeat(128);
        std::fs::write(&path, payload).unwrap();

        assert_eq!(clear_file_with_limit(&path, 32), 1);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        assert_eq!(clear_file_with_limit(&path, 32), 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn find_in_returns_newest_match_and_ignores_empty_id() {
        let path = temp_file("find-newest");
        let dir = path.parent().unwrap().to_path_buf();
        let mut first = reminder("dup-id", "codex", "2026-12-19T09:00:00+08:00");
        first.title = "旧版本".into();
        let other = reminder("other-id", "zcode", "2026-12-19T09:05:00+08:00");
        let mut second = reminder("dup-id", "codex", "2026-12-19T09:10:00+08:00");
        second.title = "新版本".into();
        append_to(&path, &first);
        append_to(&path, &other);
        append_to(&path, &second);

        assert!(find_in(&path, "").is_none());
        let found = find_in(&path, "dup-id").unwrap();
        assert_eq!(found.title, "新版本");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agents_seen_normalizes_case_and_append_prune_skip_non_regular_paths() {
        let path = temp_file("case-nonreg");
        let dir = path.parent().unwrap().to_path_buf();
        let r1 = reminder("c1", " Codex ", "2026-12-19T09:00:00+08:00");
        let r2 = reminder("c2", "ClaudeCode", "2026-12-19T09:05:00+08:00");
        append_to(&path, &r1);
        append_to(&path, &r2);

        assert_eq!(
            agents_seen(&path),
            vec!["codex".to_string(), "claudecode".to_string()]
        );
        assert_eq!(
            agents_seen_in(&[r1.clone(), r2]),
            vec!["codex".to_string(), "claudecode".to_string()]
        );

        let nonreg_dir = dir.join("not-a-file");
        std::fs::create_dir_all(&nonreg_dir).unwrap();
        append_to(&nonreg_dir, &r1);
        assert_eq!(prune_expired(&nonreg_dir, 1), 0);
        assert!(nonreg_dir.is_dir());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
