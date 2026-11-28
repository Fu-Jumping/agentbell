//! 提醒历史留底（4.6 第一步）：提醒入账时同步追加写一份本机历史文件，
//! 与现有诊断流水账（logs/gui.log）分开存放。
//!
//! 文件为「每行一条完整提醒记录」（每行一段可独立解析的数据，行首即该条提醒
//! 的发生时间，行内带助手标识），按写入顺序即时间序，方便事后按时间、按助手
//! 筛选；也保留了点开条目回到对应对话所需的全部落点信息（handoff 四档）。
//! 文件只增不删，本步不设保留天数与侧栏面板（4.6 第二步的内容）。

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
    let _guard = write_lock().lock().unwrap();
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{line}");
    }
}

/// 读出历史条目，最新的排在前面。损坏的行跳过，不中断整个视图；
/// 最多取文件里最新的 [`HISTORY_VIEW_MAX`] 条。
pub fn entries_from(path: &Path) -> Vec<Reminder> {
    let Ok(raw) = std::fs::read_to_string(path) else {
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

/// 按 id 找回一条历史记录（历史回看里点击条目回到对应对话时用）。
pub fn find_in(path: &Path, id: &str) -> Option<Reminder> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return None;
    };
    raw.lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<Reminder>(line).ok())
        .find(|reminder| reminder.id == id)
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
            cwd: r"E:\project".into(),
            handoff: "session".into(),
            message: String::new(),
            occurred_at: at.into(),
            duplicates: 1,
            transient: false,
        }
    }

    #[test]
    fn append_entries_and_find_roundtrip() {
        let path = temp_file("roundtrip");

        append_to(&path, &reminder("h-1", "workbuddy", "2026-11-28T10:00:00+08:00"));
        append_to(&path, &reminder("h-2", "zcode", "2026-11-28T11:00:00+08:00"));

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

        append_to(&path, &reminder("h-1", "workbuddy", "2026-11-28T10:00:00+08:00"));
        // 混进半行脏数据（模拟异常中断），不弄坏整个视图。
        {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            let _ = writeln!(file, "{{broken half line");
        }
        append_to(&path, &reminder("h-2", "zcode", "2026-11-28T11:00:00+08:00"));

        let entries = entries_from(&path);
        assert_eq!(entries.len(), 2, "脏行应被跳过");
        assert_eq!(entries[0].id, "h-2");

        // 回看只取最新 200 条：多出来的旧条目留在文件里，不进视图。
        for i in 0..HISTORY_VIEW_MAX {
            append_to(&path, &reminder(&format!("h-old-{i}"), "workbuddy", "2026-11-28T09:00:00+08:00"));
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
        append_to(&path, &reminder("h-new", "workbuddy", "2026-11-28T12:00:00+08:00"));
        assert_eq!(entries_from(&path).len(), 1);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
