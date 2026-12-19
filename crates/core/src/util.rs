use chrono::{Local, SecondsFormat};

pub fn now_iso() -> String {
    Local::now().to_rfc3339_opts(SecondsFormat::Millis, false)
}

pub fn clean_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut last_space = false;
    for ch in input.chars() {
        // 换行/制表符属于空白，应压缩成空格；其余控制字符直接丢弃。
        if ch.is_control() && !ch.is_whitespace() {
            continue;
        }
        if ch.is_whitespace() {
            if !last_space && !out.is_empty() {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    out.trim().to_string()
}

/// 由宿主注入的整块标签：内容不是用户真实输入，不应进入对话标题。
/// WorkBuddy / Claude Code 家族会把系统提示、后台任务通知拼进 UserPromptSubmit.prompt。
const SYSTEM_BLOCKS: &[&str] = &[
    "system-reminder",
    "task-notification",
    "command-name",
    "command-message",
    "command-args",
    "local-command-stdout",
    "ide_selection",
];

/// 移除 `<system-reminder>…</system-reminder>` 等成对块，保留用户真实输入。
pub fn strip_system_blocks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    loop {
        let mut best: Option<(usize, &str)> = None;
        for tag in SYSTEM_BLOCKS {
            let open = format!("<{tag}");
            let mut search_from = 0;
            while let Some(rel) = rest[search_from..].find(&open) {
                let pos = search_from + rel;
                let after_open = rest.as_bytes().get(pos + open.len()).copied();
                let is_boundary = matches!(
                    after_open,
                    None | Some(b'>' | b'/' | b' ' | b'\t' | b'\r' | b'\n')
                );
                if is_boundary {
                    if best.map(|(p, _)| pos < p).unwrap_or(true) {
                        best = Some((pos, *tag));
                    }
                    break;
                }
                search_from = pos + open.len();
            }
        }
        let Some((pos, tag)) = best else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let close = format!("</{tag}>");
        if let Some(end) = after.find(&close) {
            rest = &after[end + close.len()..];
        } else if let Some(gt) = after.find('>') {
            // 没有闭合标签时只丢弃标签自身，避免吞掉后面的正文。
            rest = &after[gt + 1..];
        } else {
            // 连 '>' 都没有：当普通文本保留，避免吞掉整段后续内容。
            out.push_str(after);
            break;
        }
    }
    clean_text(&out)
}

/// 去掉残留的 XML 标签与 Markdown 装饰符，产出单行标题。
/// 保留 `a < b && c > d` 比较表达式以及紧跟在标识符后的泛型（如 `Vec<String>`）。
pub fn strip_markup(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut generic_depth = 0usize;
    while let Some(ch) = chars.next() {
        if ch == '<' {
            let prev = out.chars().next_back();
            let looks_like_generic = prev.is_some_and(|p| p.is_ascii_alphanumeric() || p == '_');
            let first = chars.peek().copied();
            if looks_like_generic && first.is_some_and(|c| c.is_ascii_alphabetic() || c == '\'') {
                generic_depth += 1;
                out.push('<');
                continue;
            }
            let looks_like_tag_start = first.is_some_and(|c| c.is_ascii_alphabetic() || c == '/');
            if looks_like_tag_start {
                let mut tag = String::new();
                let mut closed = false;
                let mut valid = true;
                while let Some(&next) = chars.peek() {
                    if next == '<' {
                        valid = false;
                        break;
                    }
                    chars.next();
                    if next == '>' {
                        closed = true;
                        break;
                    }
                    tag.push(next);
                    if tag.len() >= 128 {
                        valid = false;
                        break;
                    }
                }
                if closed && valid {
                    out.push(' ');
                    continue;
                }
                out.push('<');
                out.push_str(&tag);
                continue;
            }
            out.push('<');
            continue;
        }
        if ch == '>' && generic_depth > 0 {
            generic_depth -= 1;
            out.push('>');
            continue;
        }
        if matches!(ch, '`' | '#' | '|' | '>' | '*') {
            continue;
        }
        out.push(ch);
    }
    clean_text(&out)
}

pub fn title_hint(input: &str, max: usize) -> String {
    let cleaned = strip_markup(&strip_system_blocks(input));
    let stripped = cleaned
        .trim_start_matches(['#', '*', '`', '>', '-', '|', ' '])
        .trim()
        .to_string();
    truncate(&stripped, max)
}

/// 卡片正文摘要：去掉宿主注入块与 Markdown 表格/代码装饰，压缩空白并控制长度。
pub fn readable_excerpt(input: &str, max: usize) -> String {
    let stripped = strip_system_blocks(input);
    let plain: String = stripped
        .chars()
        .filter(|c| !matches!(c, '`' | '#' | '|' | '>' | '*'))
        .collect();
    truncate(&clean_text(&plain), max)
}

pub fn truncate(input: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if input.chars().count() <= max {
        return input.to_string();
    }
    let mut out: String = input.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// 跨平台取路径末级名：同时按 `/` 与 `\` 拆分，忽略尾随分隔符与单独的 Windows 盘符（如 `C:`）。
pub fn path_last_segment(raw: &str) -> &str {
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    let last = trimmed.rsplit(['/', '\\']).next().unwrap_or("");
    let is_windows_drive =
        last.len() == 2 && last.as_bytes()[0].is_ascii_alphabetic() && last.as_bytes()[1] == b':';
    if is_windows_drive {
        ""
    } else {
        last.trim()
    }
}

pub fn project_name(cwd: &str) -> String {
    let last = path_last_segment(cwd);
    if last.is_empty() {
        "未命名项目".to_string()
    } else {
        last.to_string()
    }
}

pub fn session_short(session: &str) -> String {
    session.chars().take(6).collect()
}

/// 原子写文件：先写同目录唯一临时文件并刷盘，再替换目标文件，防止并发读到半截内容或断电损坏。
pub fn atomic_write(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let tmp = path.with_file_name(format!(
        "{file_name}.{}.{}.agentbell-tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    match replace_file_atomic(&tmp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = std::fs::remove_file(&tmp);
            Err(err)
        }
    }
}

#[cfg(windows)]
fn replace_file_atomic(tmp: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;

    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }

    let tmp_w: Vec<u16> = tmp
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_w: Vec<u16> = dst
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    for attempt in 0..6 {
        // SAFETY: tmp_w 与 dst_w 均为 NUL 结尾的有效 UTF-16 路径缓冲区。
        let ok = unsafe {
            MoveFileExW(
                tmp_w.as_ptr(),
                dst_w.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok != 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        let retryable = matches!(
            err.raw_os_error(),
            Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
        );
        if !retryable || attempt == 5 {
            return Err(err);
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    unreachable!()
}

#[cfg(not(windows))]
fn replace_file_atomic(tmp: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    std::fs::rename(tmp, dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_text_compresses_newlines_but_keeps_words() {
        assert_eq!(clean_text("第一行\n第二行\t第三行"), "第一行 第二行 第三行");
    }

    #[test]
    fn strip_system_blocks_keeps_real_user_prompt() {
        let raw = "<system-reminder data-role=\"user-context\">内部上下文</system-reminder>请重构登录模块";
        assert_eq!(strip_system_blocks(raw), "请重构登录模块");
    }

    #[test]
    fn strip_system_blocks_removes_task_notification() {
        let raw = "<task-notification><task-id>HxYazF</task-id>后台任务已完成</task-notification>";
        assert_eq!(strip_system_blocks(raw), "");
    }

    #[test]
    fn title_hint_drops_xml_and_markdown_noise() {
        assert_eq!(title_hint("#  优化首页性能  ", 40), "优化首页性能");
        assert_eq!(
            title_hint("<task-id>HxYazF</task-id> 补测试", 40),
            "HxYazF 补测试"
        );
    }

    #[test]
    fn readable_excerpt_removes_table_decorations() {
        let raw = "| # | 问题 |\n|---|---|\n| 1 | `onInspect` 为空 |";
        let out = readable_excerpt(raw, 200);
        assert!(!out.contains('|'));
        assert!(!out.contains('`'));
        assert!(!out.contains('#'));
        assert!(out.contains("onInspect"));
        assert!(out.contains("为空"));
    }

    #[test]
    fn truncate_marks_overflow() {
        assert_eq!(truncate("四个字", 4), "四个字");
        assert_eq!(truncate("一二三四五", 4), "一二三…");
        assert_eq!(truncate("一二三", 0), "");
    }

    #[test]
    fn project_name_handles_windows_and_unix_paths_cross_platform() {
        assert_eq!(project_name(r"E:\Work\agentbell"), "agentbell");
        assert_eq!(project_name(r"E:\Work\agentbell\"), "agentbell");
        assert_eq!(project_name("E:/Work/demo "), "demo");
        assert_eq!(project_name("/home/user/demo/"), "demo");
        assert_eq!(project_name(r"C:\"), "未命名项目");
        assert_eq!(project_name(""), "未命名项目");
    }

    #[test]
    fn strip_system_blocks_respects_boundaries_and_unclosed_tag() {
        assert_eq!(
            strip_system_blocks("<command-name-helper>保留我</command-name-helper>"),
            "<command-name-helper>保留我</command-name-helper>"
        );
        assert_eq!(
            strip_system_blocks("前面 <system-reminder 后面保留"),
            "前面 <system-reminder 后面保留"
        );
    }

    #[test]
    fn strip_markup_preserves_generics_and_comparisons() {
        assert_eq!(
            strip_markup("修复 Vec<String> 解析"),
            "修复 Vec<String> 解析"
        );
        assert_eq!(strip_markup("当 a < b 时报错"), "当 a < b 时报错");
        assert_eq!(
            title_hint("<task-id>HxYazF</task-id> 补测试", 40),
            "HxYazF 补测试"
        );
    }

    #[test]
    fn readable_excerpt_normalizes_whitespace_after_stripping() {
        let raw =
            "<system-reminder>噪声</system-reminder> | # | 问题 |\n|---|---|\n| 1 | `onInspect` |";
        let out = readable_excerpt(raw, 200);
        assert!(!out.contains("噪声"));
        assert!(!out.contains("  "));
        assert_eq!(out, out.trim());
    }

    #[test]
    fn atomic_write_replaces_existing_file_cleanly() {
        let dir = std::env::temp_dir().join(format!("agentbell-atomic-{}", uuid::Uuid::new_v4()));
        let path = dir.join("nested").join("data.json");
        atomic_write(&path, br#"{"v":1}"#).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), br#"{"v":1}"#);
        atomic_write(&path, br#"{"v":2,"ok":true}"#).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), br#"{"v":2,"ok":true}"#);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
