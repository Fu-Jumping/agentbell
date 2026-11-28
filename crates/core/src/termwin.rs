//! 终端窗口的自动识别匹配（调研报告 1.3 组 1 第 4 条「点击回跳自动识别终端」）。
//!
//! 落点只剩「打开目录」的会话（在终端里跑的编程助手）点击卡片时，可以先自动
//! 找出「发起这条会话的终端窗口」切过去，找不到候选再打开目录。识别的依据：
//! 常见终端的窗口标题通常带当前工作目录（Git Bash 会把 MSYS 风格路径
//! `/e/project/…` 写进标题）或项目文件夹名（VS Code 系 IDE 的窗口标题默认
//! 含工作区文件夹名）；都写不了标题时，至少认得出「这是一扇终端窗口」。
//!
//! 本文件只放纯函数：给一批窗口线索（标题 + 进程可执行文件路径），与会话的
//! 项目目录比对，排出最优候选。真实的窗口枚举与切前台是系统调用，在 GUI 侧。
//! 纯函数便于单测，也不依赖平台。

/// 一扇候选窗口的线索。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowProbe {
    /// 窗口标题。
    pub title: String,
    /// 所属进程的可执行文件完整路径，已转小写（如 `c:\windows\system32\cmd.exe`）。
    pub process: String,
}

/// 一扇窗口与项目目录的匹配强度，从高到低（取值越大越可信）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MatchTier {
    /// 标题里含完整项目目录路径（大小写与斜杠方向都做了归一）。
    ExactPath = 3,
    /// 标题里含项目目录的末级文件夹名（IDE 窗口标题的默认形态）。
    FolderName = 2,
    /// 标题对不上，但进程是已知的终端宿主（默认标题的 PowerShell/命令提示符
    /// 窗口就是这种——标题只有「Windows PowerShell」几个字）。
    KnownTerminal = 1,
}

/// 已知终端宿主的可执行文件名（小写）。终端窗口由这些进程拥有顶层窗口：
/// - Windows Terminal：`windowsterminal.exe`（`wt.exe` 是启动器，也可能持窗）
/// - 传统控制台：直接开的 PowerShell / pwsh / cmd，顶层窗口归它们自己
/// - 独立终端：mintty（Git Bash）、Alacritty、WezTerm、Hyper、Tabby
/// - VS Code 系 IDE：集成终端跑在主窗口里，窗口标题带工作区文件夹名，
///   是编程助手最常见的运行处之一
const TERMINAL_EXES: &[&str] = &[
    "windowsterminal.exe",
    "wt.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "mintty.exe",
    "alacritty.exe",
    "wezterm-gui.exe",
    "hyper.exe",
    "tabby.exe",
    "code.exe",
    "code - insiders.exe",
    "cursor.exe",
    "windsurf.exe",
    "qoder.exe",
    "trae.exe",
    "trae cn.exe",
];

/// 进程是否是已知的终端宿主：可执行文件路径以名单里的文件名结尾即算。
/// 结尾处必须正好是路径分隔符或整个字符串（`zcode.exe` 不能因为以
/// `code.exe` 结尾就算成 VS Code）。
pub fn is_known_terminal_process(process: &str) -> bool {
    let process = process.trim().to_lowercase();
    if process.is_empty() {
        return false;
    }
    TERMINAL_EXES.iter().any(|exe| {
        match process.strip_suffix(exe) {
            Some(prefix) => prefix.is_empty() || prefix.ends_with('\\') || prefix.ends_with('/'),
            None => false,
        }
    })
}

/// 这些助手的会话跑在自家图形窗口里（有自己的深链/直达开关/专属聚焦链路），
/// 「发起会话的窗口」不是终端，自动识别只会张冠李戴——落点识别跳过它们。
pub const GUI_HOST_AGENTS: &[&str] = &["dsh", "trae", "zcode", "workbuddy", "qodercn"];

/// 某个助手的会话是否可能跑在终端里（自动识别终端窗口只对这类助手生效）。
pub fn agent_runs_in_terminal(agent: &str) -> bool {
    !GUI_HOST_AGENTS
        .iter()
        .any(|known| known == &agent.trim().to_lowercase())
}

/// 路径的归一化：小写、斜杠统一为反斜杠、去掉首尾空白与结尾分隔符。
/// 标题与目录两侧都用它，`E:\x\y`、`e:/x/y`、`E:/x/y\` 才能对上。
fn normalize_path(input: &str) -> String {
    let trimmed = input.trim().trim_matches('"');
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        match ch {
            '/' => out.push('\\'),
            c if c.is_uppercase() => out.extend(c.to_lowercase()),
            c => out.push(c),
        }
    }
    out.trim_end_matches('\\').to_string()
}

/// 把标题里的 MSYS 风格路径段（Git Bash 的 `/e/project/…`）换成 Windows 形态
/// `E:\project\…`。Git Bash 的默认提示符把工作目录以这种写法写进窗口标题，
/// 不转换的话完整路径匹配会对不上。只认「斜杠 + 单个字母 + 斜杠」开头、
/// 前面是标题开头 / 空白 / 冒号 / `;` / `(` 的段，避免把网址里的 `/a/` 之类
/// 误当盘符。换不动就原样返回（两种形态的标题都会被完整路径匹配试一遍）。
fn msys_path_to_windows(title: &str) -> String {
    let chars: Vec<char> = title.chars().collect();
    let mut out = String::with_capacity(title.len());
    let mut i = 0;
    // 正在换算的路径段内：段里其余的「/」跟着换成「\」，遇到路径外的字符就停。
    let mut in_path = false;
    while i < chars.len() {
        let starts_segment =
            i == 0 || matches!(chars[i - 1], ' ' | ':' | ';' | '(' | '[' | '"' | '\'');
        if starts_segment
            && chars[i] == '/'
            && i + 2 < chars.len()
            && chars[i + 1].is_ascii_alphabetic()
            && chars[i + 2] == '/'
        {
            out.extend(chars[i + 1].to_uppercase());
            out.push(':');
            out.push('\\');
            in_path = true;
            i += 3; // 「/e/」一段换成「E:\」，段内其余的「/」见下面的统一转
            continue;
        }
        if in_path && chars[i] == '/' {
            out.push('\\');
            i += 1;
            continue;
        }
        if in_path && !(chars[i].is_alphanumeric() || matches!(chars[i], '_' | '-' | '.' | '\\')) {
            in_path = false;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// 项目目录的末级文件夹名（小写）。太短的名字（单个字符）做标题匹配只会
/// 误中一堆无关窗口，按「对不上」处理。
pub fn folder_name(cwd: &str) -> String {
    let name = std::path::Path::new(cwd.trim())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim()
        .to_lowercase();
    (name.chars().count() >= 2).then_some(name).unwrap_or_default()
}

/// 一扇窗口与会话项目目录的匹配强度。cwd 为空时一律对不上。
pub fn match_window(probe: &WindowProbe, cwd: &str) -> Option<MatchTier> {
    let cwd_norm = normalize_path(cwd);
    if cwd_norm.is_empty() {
        return None;
    }
    let title_norm = normalize_path(&probe.title);
    if title_norm.contains(&cwd_norm) {
        return Some(MatchTier::ExactPath);
    }
    // Git Bash 的标题是 MSYS 路径，先换算再试一遍完整路径匹配。
    let title_msys = normalize_path(&msys_path_to_windows(&probe.title));
    if title_msys != title_norm && title_msys.contains(&cwd_norm) {
        return Some(MatchTier::ExactPath);
    }
    let folder = folder_name(cwd);
    if !folder.is_empty() && title_norm.contains(&folder) {
        return Some(MatchTier::FolderName);
    }
    if is_known_terminal_process(&probe.process) {
        return Some(MatchTier::KnownTerminal);
    }
    None
}

/// 从一批窗口线索里挑出该切过去的那扇，返回（序号，匹配强度）。
///
/// 排序：完整路径匹配 > 文件夹名匹配 > 已知终端。同强度取枚举序更靠前的
/// 一扇——窗口枚举按屏幕叠放次序（最近动过的在最上），并列时优先用户
/// 最近用过的那扇。只有已知终端、又不止一扇时宁可不猜：标题都对不上的
/// 好几扇终端，猜中的把握不到一半，切错窗口比打开目录更添乱。
pub fn pick_best_window(probes: &[WindowProbe], cwd: &str) -> Option<(usize, MatchTier)> {
    if cwd.trim().is_empty() {
        return None;
    }
    let ranks: Vec<Option<MatchTier>> = probes.iter().map(|p| match_window(p, cwd)).collect();
    for tier in [
        MatchTier::ExactPath,
        MatchTier::FolderName,
        MatchTier::KnownTerminal,
    ] {
        // 已知终端档特殊：只有一扇才敢切，多扇不猜（先数再找）。
        if tier == MatchTier::KnownTerminal
            && ranks.iter().filter(|r| **r == Some(tier)).count() != 1
        {
            continue;
        }
        if let Some((index, _)) = ranks
            .iter()
            .enumerate()
            .find(|(_, rank)| **rank == Some(tier))
        {
            return Some((index, tier));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(title: &str, process: &str) -> WindowProbe {
        WindowProbe {
            title: title.to_string(),
            process: process.to_string(),
        }
    }

    // ---------------- 进程名单 ----------------

    #[test]
    fn known_terminal_processes_recognized_by_exe_suffix() {
        assert!(is_known_terminal_process(
            r"C:\Program Files\WindowsApps\...\WindowsTerminal.exe"
        ));
        assert!(is_known_terminal_process(r"C:\Windows\system32\cmd.exe"));
        assert!(is_known_terminal_process(r"C:\Program Files\Git\usr\bin\mintty.exe"));
        assert!(is_known_terminal_process(r"E:\software\Microsoft VS Code\Code.exe"));
        assert!(is_known_terminal_process(r"E:\...\Trae CN\Trae CN.exe"));
        // 大小写差异要吃下（枚举时已转小写，这里再兜一层）。
        assert!(is_known_terminal_process(r"C:\TOOLS\Alacritty.EXE"));
        // 非终端进程一律不算。
        assert!(!is_known_terminal_process(r"C:\Windows\explorer.exe"));
        assert!(!is_known_terminal_process(r"E:\software\develop\ai\zcode\ZCode.exe"));
        assert!(!is_known_terminal_process(""));
        assert!(!is_known_terminal_process("cmd")); // 缺 .exe 后缀不算
    }

    #[test]
    fn gui_host_agents_are_excluded_from_terminal_detection() {
        for gui in ["dsh", "trae", "zcode", "workbuddy", "qodercn"] {
            assert!(!agent_runs_in_terminal(gui), "{gui} 不应做终端识别");
        }
        for term in ["claudecode", "codex", "generic", ""].iter() {
            assert!(agent_runs_in_terminal(term), "{term} 应做终端识别");
        }
        // 大小写写歪了也认得出来。
        assert!(agent_runs_in_terminal("ClaudeCode"));
    }

    // ---------------- 路径归一与 MSYS 换算 ----------------

    #[test]
    fn normalize_path_unifies_case_and_slashes() {
        assert_eq!(normalize_path(r"E:\Project\Demo"), r"e:\project\demo");
        assert_eq!(normalize_path("e:/project/demo/"), r"e:\project\demo");
        assert_eq!(normalize_path(r#""E:\Project\Demo""#), r"e:\project\demo");
        assert_eq!(normalize_path("  "), "");
    }

    #[test]
    fn msys_path_conversion_turns_slash_drive_into_windows_path() {
        // Git Bash 标题的典型形态：MINGW64:/e/project/demo 或独立一段 /e/…。
        assert_eq!(
            msys_path_to_windows("MINGW64:/e/project/demo"),
            "MINGW64:E:\\project\\demo"
        );
        assert_eq!(msys_path_to_windows("/e/x"), "E:\\x");
        assert_eq!(msys_path_to_windows("bash - /c/Users me"), "bash - C:\\Users me");
        // 网址里的 /a/ 不该被误当盘符。
        assert_eq!(msys_path_to_windows("https://a/b"), "https://a/b");
        assert_eq!(msys_path_to_windows("plain title"), "plain title");
    }

    #[test]
    fn folder_name_takes_last_segment_and_rejects_single_char() {
        assert_eq!(folder_name(r"E:\project\code\agentbell"), "agentbell");
        assert_eq!(folder_name("e:/proj/中文项目/"), "中文项目");
        assert_eq!(folder_name(r"C:\"), "", "只有盘符没有文件夹名");
        assert_eq!(folder_name(r"E:\x"), "", "单字符文件夹名不参与匹配");
        assert_eq!(folder_name(""), "");
    }

    // ---------------- 单窗匹配强度 ----------------

    #[test]
    fn exact_path_matches_across_slash_case_and_msys_forms() {
        const CWD: &str = r"E:\project\code\agentbell";
        // Windows 风格完整路径（PowerShell 定制标题常见）。
        assert_eq!(
            match_window(&probe("E:/project/code/agentbell - pwsh", "pwsh.exe"), CWD),
            Some(MatchTier::ExactPath)
        );
        // Git Bash 的 MSYS 风格标题。
        assert_eq!(
            match_window(&probe("MINGW64:/e/project/code/agentbell", "mintty.exe"), CWD),
            Some(MatchTier::ExactPath)
        );
        // 目录收尾多一个斜杠也能对上。
        assert_eq!(
            match_window(&probe(r"e:\project\code\agentbell\", "windowsterminal.exe"), CWD),
            Some(MatchTier::ExactPath)
        );
    }

    #[test]
    fn folder_name_matches_ide_window_titles() {
        const CWD: &str = r"E:\project\code\agentbell";
        // VS Code 系窗口标题的默认形态：「文件名 - 文件夹名 - Visual Studio Code」。
        assert_eq!(
            match_window(
                &probe("main.rs - agentbell - Visual Studio Code", r"E:\VS Code\Code.exe"),
                CWD
            ),
            Some(MatchTier::FolderName)
        );
        // 文件夹名撞上别的窗口标题也照算（排序靠完整路径压住它，误中风险如实保留）。
        assert_eq!(
            match_window(&probe("agentbell 笔记 - 记事本", "notepad.exe"), CWD),
            Some(MatchTier::FolderName)
        );
    }

    #[test]
    fn known_terminal_without_title_match_counts_only_as_last_tier() {
        // 默认标题的 PowerShell 窗口：标题只有应用名，进程认得出是终端。
        assert_eq!(
            match_window(&probe("Windows PowerShell", r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"), r"E:\proj"),
            Some(MatchTier::KnownTerminal)
        );
        // cmd 自己的默认标题是它的完整路径，不含项目目录。
        assert_eq!(
            match_window(&probe(r"C:\Windows\system32\cmd.exe", r"C:\Windows\system32\cmd.exe"), r"E:\proj"),
            Some(MatchTier::KnownTerminal)
        );
        // 非终端进程 + 标题对不上：完全不算候选。
        assert_eq!(
            match_window(&probe("设置", "explorer.exe"), r"E:\proj"),
            None
        );
    }

    #[test]
    fn match_window_needs_cwd_and_respects_tier_precedence() {
        // 没有 cwd 时一律对不上。
        assert_eq!(match_window(&probe("任意", "cmd.exe"), "  "), None);
        // 同一扇窗口标题同时含完整路径与文件夹名时，按更强的完整路径档算。
        assert_eq!(
            match_window(
                &probe(r"e:\proj\demo e:\proj\demo", "wt.exe"),
                r"E:\PROJ\DEMO"
            ),
            Some(MatchTier::ExactPath)
        );
    }

    // ---------------- 候选排序 ----------------

    #[test]
    fn pick_best_prefers_exact_path_over_folder_over_known_terminal() {
        let probes = vec![
            probe("e:/proj/demo - pwsh", "pwsh.exe"),            // 完整路径
            probe("demo - Visual Studio Code", r"C:\Code\Code.exe"), // 文件夹名
            probe("Windows PowerShell", r"C:\...\powershell.exe"),   // 仅终端
        ];
        assert_eq!(
            pick_best_window(&probes, r"E:\proj\demo"),
            Some((0, MatchTier::ExactPath))
        );
        // 去掉完整路径那扇后文件夹名档顶上。
        assert_eq!(
            pick_best_window(&probes[1..], r"E:\proj\demo"),
            Some((0, MatchTier::FolderName))
        );
        // 只剩终端那扇：唯一一扇也敢切。
        assert_eq!(
            pick_best_window(&probes[2..], r"E:\proj\demo"),
            Some((0, MatchTier::KnownTerminal))
        );
    }

    #[test]
    fn pick_best_returns_first_of_equal_rank() {
        // 两扇都含完整路径：取枚举序更靠前的（屏幕叠放次序里更靠顶、
        // 更可能是用户最近用过的）。
        let probes = vec![
            probe("e:/proj/demo (tab 2)", "windowsterminal.exe"),
            probe("e:/proj/demo (tab 1)", "windowsterminal.exe"),
        ];
        assert_eq!(
            pick_best_window(&probes, r"E:\proj\demo"),
            Some((0, MatchTier::ExactPath))
        );
    }

    #[test]
    fn pick_best_refuses_to_guess_between_unmatched_terminals() {
        // 两扇终端标题都对不上项目：不知道是哪扇，不猜，退回打开目录。
        let probes = vec![
            probe("Windows PowerShell", r"C:\...\powershell.exe"),
            probe(r"C:\Windows\system32\cmd.exe", r"C:\Windows\system32\cmd.exe"),
        ];
        assert_eq!(pick_best_window(&probes, r"E:\proj\demo"), None);
        // 只有一扇对不上标题的终端时才按已知终端档切过去。
        assert_eq!(
            pick_best_window(&probes[..1], r"E:\proj\demo"),
            Some((0, MatchTier::KnownTerminal))
        );
    }

    #[test]
    fn pick_best_ignores_non_candidates_and_empty_cwd() {
        assert_eq!(pick_best_window(&[], r"E:\proj"), None);
        assert_eq!(
            pick_best_window(&[probe("无标题相关", "explorer.exe")], r"E:\proj"),
            None
        );
        assert_eq!(pick_best_window(&[probe("e:/proj", "cmd.exe")], ""), None);
    }
}
