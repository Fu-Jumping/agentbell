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
            if let Some(pos) = rest.find(&open) {
                if best.map(|(p, _)| pos < p).unwrap_or(true) {
                    best = Some((pos, *tag));
                }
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
            break;
        }
    }
    clean_text(&out)
}

/// 去掉残留的 XML 标签与 Markdown 装饰符，产出单行标题。
pub fn strip_markup(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '<' {
            let mut tag = String::new();
            let mut closed = false;
            while let Some(&next) = chars.peek() {
                chars.next();
                if next == '>' {
                    closed = true;
                    break;
                }
                tag.push(next);
                if tag.len() >= 128 {
                    break;
                }
            }
            if closed {
                out.push(' ');
            } else {
                out.push('<');
                out.push_str(&tag);
            }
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

/// 卡片正文摘要：去掉 Markdown 表格/代码装饰，控制长度。
pub fn readable_excerpt(input: &str, max: usize) -> String {
    let plain: String = clean_text(input)
        .chars()
        .filter(|c| !matches!(c, '`' | '#' | '|' | '>' | '*'))
        .collect();
    truncate(&plain, max)
}

pub fn truncate(input: &str, max: usize) -> String {
    if input.chars().count() <= max {
        return input.to_string();
    }
    let mut out: String = input.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

pub fn project_name(cwd: &str) -> String {
    std::path::Path::new(cwd)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("未命名项目")
        .to_string()
}

pub fn session_short(session: &str) -> String {
    session.chars().take(6).collect()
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
        assert_eq!(title_hint("<task-id>HxYazF</task-id> 补测试", 40), "HxYazF 补测试");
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
    }
}
