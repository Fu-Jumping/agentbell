//! 自动检查：命令行源码里给人看的文字都必须走五语词典，不允许残留没翻译的中文。
//!
//! 扫描 main.rs、integrations.rs、codex_health.rs（命令行）与对话接入服务的
//! main.rs（crates/mcp）四份源码里的字符串字面量。
//! 下面几种不算漏翻：
//! - 注释；
//! - 测试代码；
//! - DSH 插件脚本（整段是交给 Node 运行的脚本，单独维护）；
//! - 写给别的程序读的介绍文字（见 ALLOWED）：它们落在别人的配置文件里，
//!   按约定保持中文原文，不随界面语言变化。

const SOURCES: &[(&str, &str)] = &[
    ("main.rs", include_str!("main.rs")),
    ("integrations.rs", include_str!("integrations.rs")),
    ("codex_health.rs", include_str!("codex_health.rs")),
    (
        "mcp/main.rs",
        include_str!("../../../crates/mcp/src/main.rs"),
    ),
    (
        "gui/pipe.rs",
        include_str!("../../../crates/gui/src/pipe.rs"),
    ),
    ("gui/win.rs", include_str!("../../../crates/gui/src/win.rs")),
];

/// 写给别的程序读的内容：插件清单与市场清单里的介绍、补丁文件开头的说明，以及运行期按语言替换的内部占位词。
const ALLOWED: &[&str] = &[
    "\"AgentBell：",
    "\"AgentBell 托管本地插件市场\"",
    "\"AgentBell 强提醒接入插件\"",
    "\"# AgentBell：",
    "\"已隐藏\"",
];

fn is_han(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c)
}

/// 取出一行代码里的字符串字面量（带引号）。字符字面量（如 '"'）里的引号不算。
fn string_literals(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\'' {
            // 字符字面量最多 4 个字符（两个引号加一个转义）；生命周期标注后面不会紧跟引号。
            let close = (i + 2..chars.len().min(i + 5)).find(|&j| chars[j] == '\'');
            match close {
                Some(close) if chars[i + 1] == '\\' || close == i + 2 => i = close + 1,
                _ => i += 1,
            }
            continue;
        }
        if chars[i] != '"' {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < chars.len() && chars[j] != '"' {
            j += if chars[j] == '\\' { 2 } else { 1 };
        }
        let end = j.min(chars.len() - 1);
        out.push(chars[i..=end].iter().collect());
        i = end + 1;
    }
    out
}

#[test]
fn user_facing_text_has_no_untranslated_chinese() {
    let mut leaks = Vec::new();
    for (name, source) in SOURCES {
        let mut in_raw = false;
        let mut pending_test = false;
        let mut in_test_block = false;
        let mut test_brace_depth: i32 = 0;
        for (index, line) in source.lines().enumerate() {
            let trimmed = line.trim();
            if in_test_block {
                for ch in line.chars() {
                    if ch == '{' {
                        test_brace_depth += 1;
                    } else if ch == '}' {
                        test_brace_depth -= 1;
                    }
                }
                if test_brace_depth <= 0 {
                    in_test_block = false;
                    test_brace_depth = 0;
                }
                continue;
            }
            if pending_test {
                if trimmed.is_empty() || trimmed.starts_with("#[") || trimmed.starts_with("//") {
                    continue;
                }
                if trimmed.contains('{') {
                    pending_test = false;
                    for ch in line.chars() {
                        if ch == '{' {
                            test_brace_depth += 1;
                        } else if ch == '}' {
                            test_brace_depth -= 1;
                        }
                    }
                    if test_brace_depth > 0 {
                        in_test_block = true;
                    } else {
                        test_brace_depth = 0;
                    }
                    continue;
                }
                if trimmed.ends_with(';') {
                    // `#[cfg(test)] mod foo;` 只是模块声明，不是内联测试块。
                    pending_test = false;
                    continue;
                }
                pending_test = false;
                continue;
            }
            if trimmed == "#[cfg(test)]" {
                pending_test = true;
                continue;
            }
            if in_raw {
                in_raw = !line.contains("\"#");
                continue;
            }
            let code_part = line.split("//").next().unwrap_or("");
            let code_trimmed = code_part.trim_start();
            if code_trimmed.is_empty() {
                continue;
            }
            // 跨行的原始字符串（DSH 插件脚本）：先剥离行注释再判断 r#"，防止注释里出现 r#" 误吞后续代码。
            if code_part.contains("r#\"") && !code_part.contains("\"#") {
                in_raw = true;
                continue;
            }
            for literal in string_literals(line) {
                if !literal.chars().any(is_han) {
                    continue;
                }
                if ALLOWED.iter().any(|allowed| literal.contains(allowed)) {
                    continue;
                }
                leaks.push(format!("{name}:{}: {}", index + 1, literal));
            }
        }
    }
    assert!(
        leaks.is_empty(),
        "下面这些字符串里有没走词典的中文，换语言时不会被翻译：\n{}",
        leaks.join("\n")
    );
}

/// 检查本身要可靠：给它一段含各种写法的代码，取出的字面量要不多不少。
#[test]
fn literal_scanner_ignores_char_quotes_and_handles_escapes() {
    let line = r#"let s = format!("a \" b"); let q = '"'; let t = "中文"; let u = "x\\";"#;
    let found = string_literals(line);
    assert_eq!(found.len(), 3, "{found:?}");
    assert_eq!(found[1], "\"中文\"");
    assert_eq!(found[2], "\"x\\\\\"");
    assert_eq!(string_literals("let lifetime: &'a str = \"\";").len(), 1);
    assert!(string_literals("let c = '\\n';").is_empty());
}
