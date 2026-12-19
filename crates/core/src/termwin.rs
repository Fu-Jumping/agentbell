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
/// - 独立终端：mintty（Git Bash）、Alacritty、WezTerm、Hyper、Tabby、Warp
/// - VS Code 系 IDE：集成终端跑在主窗口里，窗口标题带工作区文件夹名，
///   是编程助手最常见的运行处之一
/// - JetBrains 系 IDE（第 7 波补充）：编程助手同样常跑在其内置终端里，
///   窗口标题默认带项目名；各家的 64 位启动器就是「产品名 + 64.exe」
///   （Android Studio 例外，是 `studio64.exe`）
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
    "warp.exe",
    "code.exe",
    "code - insiders.exe",
    "cursor.exe",
    "windsurf.exe",
    "qoder.exe",
    "trae.exe",
    "trae cn.exe",
    "idea64.exe",
    "pycharm64.exe",
    "webstorm64.exe",
    "goland64.exe",
    "clion64.exe",
    "rider64.exe",
    "phpstorm64.exe",
    "rubymine64.exe",
    "datagrip64.exe",
    "studio64.exe",
];

/// 用户补充的常用编辑器/终端程序名（第 7 波）：内置名单没覆盖的小众终端或
/// 自带终端的编辑器（如 Sublime、Nova 的用户自报家门）。匹配与内置名单
/// 同一套「路径以名单里的名字结尾」口径，大小写差异由调用方归一。
fn process_matches_list(process: &str, extras: &[String]) -> bool {
    let path_suffix = |exe: &str| {
        if exe.is_empty() {
            return false;
        }
        match process.strip_suffix(exe) {
            Some(prefix) => prefix.is_empty() || prefix.ends_with('\\') || prefix.ends_with('/'),
            None => false,
        }
    };
    TERMINAL_EXES.iter().any(|exe| path_suffix(exe))
        || extras
            .iter()
            .any(|exe| path_suffix(exe.trim().to_lowercase().as_str()))
}

/// 进程是否是已知的终端宿主：可执行文件路径以名单里的文件名结尾即算。
/// 结尾处必须正好是路径分隔符或整个字符串（`zcode.exe` 不能因为以
/// `code.exe` 结尾就算成 VS Code）。
pub fn is_known_terminal_process(process: &str) -> bool {
    is_known_terminal_process_with(&[], process)
}

/// 带用户补充名单的版本（第 7 波）：内置名单之外，用户补充的程序名同样算
/// 已知终端/编辑器。补充名单里的大小写差异在比对前归一为小写。
pub fn is_known_terminal_process_with(extras: &[String], process: &str) -> bool {
    let process = process.trim().to_lowercase();
    if process.is_empty() {
        return false;
    }
    process_matches_list(&process, extras)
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

/// 路径的归一化：小写、斜杠统一为反斜杠、去掉首尾空白与结尾分隔符（保留盘符根如 `c:\`）。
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
    let stripped = out.trim_end_matches('\\');
    if stripped.len() == 2
        && stripped.as_bytes()[0].is_ascii_alphabetic()
        && stripped.as_bytes()[1] == b':'
        && out.len() > 2
    {
        format!("{stripped}\\")
    } else {
        stripped.to_string()
    }
}

/// 检查 needle 在 haystack 中出现时，前后边界是否符合路径/词语边界，
/// 避免 `e:\work\app` 误中 `e:\work\app-v2`、或短目录 `ai` 误中 `gmail`/`main.rs`。
fn contains_bounded(haystack: &str, needle: &str, is_path: bool) -> bool {
    if needle.is_empty() {
        return false;
    }
    let is_path_word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
    let mut start = 0;
    while let Some(rel) = haystack[start..].find(needle) {
        let pos = start + rel;
        let end = pos + needle.len();
        let before = haystack[..pos].chars().next_back();
        let after = haystack[end..].chars().next();
        let before_ok = match before {
            None => true,
            Some(c) if is_path => !(c.is_alphanumeric() || c == '_'),
            Some(c) => !is_path_word(c),
        };
        let after_ok = match after {
            None => true,
            Some(c) if is_path => !is_path_word(c),
            Some(c) => !is_path_word(c),
        };
        if before_ok && after_ok {
            return true;
        }
        start = pos + needle.chars().next().map(char::len_utf8).unwrap_or(1);
    }
    false
}

/// 把标题里的 MSYS 风格路径段（Git Bash 的 `/e/work/…`）换成 Windows 形态
/// `E:\work\…`。Git Bash 的默认提示符把工作目录以这种写法写进窗口标题，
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

/// 项目目录的末级文件夹名（小写，跨平台拆分 `/` 与 `\`）。太短的名字（单个字符）做标题匹配只会
/// 误中一堆无关窗口，按「对不上」处理。
pub fn folder_name(cwd: &str) -> String {
    let name = crate::util::path_last_segment(cwd).to_lowercase();
    if name.chars().count() >= 2 {
        name
    } else {
        String::new()
    }
}

/// 终端窗口匹配规则（第 7 波 terminal-match-rules）。
///
/// 默认值即改动前行为：不严格、无补充名单。`strict` 开启后，只认已知终端
/// /编辑器进程（内置名单 + 补充名单）拥有的窗口——记事本、浏览器这类标题
/// 碰巧带项目文件夹名的窗口不再误中；`extra_exes` 是用户补充的常用编辑器
/// /终端程序名，与内置名单同一套「路径以名单里的名字结尾」口径。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MatchRules {
    /// 严格模式：非已知终端/编辑器进程的窗口一律不算候选。
    pub strict: bool,
    /// 用户补充的程序名清单（如 `idea64.exe`、`warp.exe`），比对前转小写。
    pub extra_exes: Vec<String>,
}

impl MatchRules {
    /// 进程是否算已知的终端/编辑器：补充名单在严格与非严格两档同样生效。
    fn process_is_known(&self, process: &str) -> bool {
        is_known_terminal_process_with(&self.extra_exes, process)
    }
}

/// 一扇窗口与会话项目目录的匹配强度。cwd 为空时一律对不上。
///
/// 保留无参规则的原签名给旧调用方与测试：行为等同 [`match_window_with_rules`]
/// 配默认规则（不严格、无补充名单）。
pub fn match_window(probe: &WindowProbe, cwd: &str) -> Option<MatchTier> {
    match_window_with_rules(probe, cwd, &MatchRules::default())
}

/// 带规则的匹配（第 7 波）：严格模式下，进程不是已知终端/编辑器的窗口
/// 一律不算候选——标题碰巧带项目名的记事本、浏览器不再误切。
pub fn match_window_with_rules(
    probe: &WindowProbe,
    cwd: &str,
    rules: &MatchRules,
) -> Option<MatchTier> {
    let cwd_norm = normalize_path(cwd);
    if cwd_norm.is_empty() {
        return None;
    }
    if rules.strict && !rules.process_is_known(&probe.process) {
        return None;
    }
    let title_norm = normalize_path(&probe.title);
    if cwd_norm.len() >= 4 && contains_bounded(&title_norm, &cwd_norm, true) {
        return Some(MatchTier::ExactPath);
    }
    // Git Bash 的标题是 MSYS 路径，先换算再试一遍完整路径匹配。
    let title_msys = normalize_path(&msys_path_to_windows(&probe.title));
    if cwd_norm.len() >= 4
        && title_msys != title_norm
        && contains_bounded(&title_msys, &cwd_norm, true)
    {
        return Some(MatchTier::ExactPath);
    }
    let folder = folder_name(cwd);
    if !folder.is_empty() && contains_bounded(&title_norm, &folder, false) {
        return Some(MatchTier::FolderName);
    }
    if rules.process_is_known(&probe.process) {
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
    pick_best_window_with_rules(probes, cwd, &MatchRules::default())
}

/// 带规则的候选排序（第 7 波）：排序与「多扇不猜」口径与 [`pick_best_window`]
/// 完全一致，单窗匹配走 [`match_window_with_rules`]。
pub fn pick_best_window_with_rules(
    probes: &[WindowProbe],
    cwd: &str,
    rules: &MatchRules,
) -> Option<(usize, MatchTier)> {
    if cwd.trim().is_empty() {
        return None;
    }
    let ranks: Vec<Option<MatchTier>> = probes
        .iter()
        .map(|p| match_window_with_rules(p, cwd, rules))
        .collect();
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

/// 某个助手是否在「优先切回终端窗口」清单里（第 7 波 agent-handoff-preference）。
///
/// 同时具备桌面端与命令行版的助手（如 Codex，深链只会拉起桌面端），用户把
/// 它放进清单后，点击卡片优先切回发起会话的终端窗口。比对不区分大小写；
/// 清单为空、agent 为空一律不命中——默认全部「自动（按助手默认方式）」，
/// 与改动前行为完全一致。
pub fn agent_is_terminal_first(agent: &str, list: &[String]) -> bool {
    let agent = agent.trim().to_lowercase();
    !agent.is_empty() && list.iter().any(|id| id.trim().to_lowercase() == agent)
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
        assert!(is_known_terminal_process(
            r"C:\Program Files\Git\usr\bin\mintty.exe"
        ));
        assert!(is_known_terminal_process(
            r"E:\Apps\Microsoft VS Code\Code.exe"
        ));
        assert!(is_known_terminal_process(r"E:\...\Trae CN\Trae CN.exe"));
        // 大小写差异要吃下（枚举时已转小写，这里再兜一层）。
        assert!(is_known_terminal_process(r"C:\TOOLS\Alacritty.EXE"));
        // 非终端进程一律不算。
        assert!(!is_known_terminal_process(r"C:\Windows\explorer.exe"));
        assert!(!is_known_terminal_process(r"E:\Apps\ZCode\ZCode.exe"));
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
        assert_eq!(normalize_path(r"E:\Work\Demo"), r"e:\work\demo");
        assert_eq!(normalize_path("e:/work/demo/"), r"e:\work\demo");
        assert_eq!(normalize_path(r#""E:\Work\Demo""#), r"e:\work\demo");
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
        assert_eq!(
            msys_path_to_windows("bash - /c/Users me"),
            "bash - C:\\Users me"
        );
        // 网址里的 /a/ 不该被误当盘符。
        assert_eq!(msys_path_to_windows("https://a/b"), "https://a/b");
        assert_eq!(msys_path_to_windows("plain title"), "plain title");
    }

    #[test]
    fn folder_name_takes_last_segment_and_rejects_single_char() {
        assert_eq!(folder_name(r"E:\Work\agentbell"), "agentbell");
        assert_eq!(folder_name("e:/proj/中文项目/"), "中文项目");
        assert_eq!(folder_name(r"C:\"), "", "只有盘符没有文件夹名");
        assert_eq!(folder_name(r"E:\x"), "", "单字符文件夹名不参与匹配");
        assert_eq!(folder_name(""), "");
    }

    // ---------------- 单窗匹配强度 ----------------

    #[test]
    fn exact_path_matches_across_slash_case_and_msys_forms() {
        const CWD: &str = r"E:\Work\agentbell";
        // Windows 风格完整路径（PowerShell 定制标题常见）。
        assert_eq!(
            match_window(&probe("E:/Work/agentbell - pwsh", "pwsh.exe"), CWD),
            Some(MatchTier::ExactPath)
        );
        // Git Bash 的 MSYS 风格标题。
        assert_eq!(
            match_window(&probe("MINGW64:/e/work/agentbell", "mintty.exe"), CWD),
            Some(MatchTier::ExactPath)
        );
        // 目录收尾多一个斜杠也能对上。
        assert_eq!(
            match_window(&probe(r"e:\work\agentbell\", "windowsterminal.exe"), CWD),
            Some(MatchTier::ExactPath)
        );
    }

    #[test]
    fn folder_name_matches_ide_window_titles() {
        const CWD: &str = r"E:\Work\agentbell";
        // VS Code 系窗口标题的默认形态：「文件名 - 文件夹名 - Visual Studio Code」。
        assert_eq!(
            match_window(
                &probe(
                    "main.rs - agentbell - Visual Studio Code",
                    r"E:\VS Code\Code.exe"
                ),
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
            match_window(
                &probe(
                    "Windows PowerShell",
                    r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"
                ),
                r"E:\proj"
            ),
            Some(MatchTier::KnownTerminal)
        );
        // cmd 自己的默认标题是它的完整路径，不含项目目录。
        assert_eq!(
            match_window(
                &probe(
                    r"C:\Windows\system32\cmd.exe",
                    r"C:\Windows\system32\cmd.exe"
                ),
                r"E:\proj"
            ),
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
            probe("e:/proj/demo - pwsh", "pwsh.exe"), // 完整路径
            probe("demo - Visual Studio Code", r"C:\Code\Code.exe"), // 文件夹名
            probe("Windows PowerShell", r"C:\...\powershell.exe"), // 仅终端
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
            probe(
                r"C:\Windows\system32\cmd.exe",
                r"C:\Windows\system32\cmd.exe",
            ),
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

    // ---------------- 第 7 波：内置补充名单 / 匹配规则 / 优先切终端 ----------------

    #[test]
    fn jetbrains_and_warp_exes_are_recognized() {
        // 第 7 波顺手补进内置名单的 JetBrains 各家 64 位启动器与 Warp。
        assert!(is_known_terminal_process(
            r"C:\Program Files\JetBrains\IntelliJ IDEA 2024.2\bin\idea64.exe"
        ));
        assert!(is_known_terminal_process(
            r"D:\tools\PyCharm 2024.1\bin\pycharm64.exe"
        ));
        assert!(is_known_terminal_process(
            r"E:\...\WebStorm\bin\webstorm64.exe"
        ));
        assert!(is_known_terminal_process(
            r"E:\...\GoLand 2024.2\bin\goland64.exe"
        ));
        assert!(is_known_terminal_process(r"E:\...\CLion\bin\clion64.exe"));
        assert!(is_known_terminal_process(r"E:\...\Rider\bin\rider64.exe"));
        assert!(is_known_terminal_process(
            r"E:\...\PhpStorm\bin\phpstorm64.exe"
        ));
        assert!(is_known_terminal_process(
            r"E:\...\RubyMine\bin\rubymine64.exe"
        ));
        assert!(is_known_terminal_process(
            r"E:\...\DataGrip\bin\datagrip64.exe"
        ));
        assert!(is_known_terminal_process(
            r"C:\Program Files\Android\Android Studio\bin\studio64.exe"
        ));
        assert!(is_known_terminal_process(
            r"C:\Users\me\AppData\Local\warp\warp.exe"
        ));
        // 结尾必须是整段名字：`myidea64.exe` 不能因为以 `idea64.exe` 结尾就算成 IDEA。
        assert!(!is_known_terminal_process(r"E:\Apps\myidea64.exe"));
    }

    #[test]
    fn extra_exes_are_recognized_by_with_variant() {
        // 补充名单里的程序与内置名单同一套「路径以名单里的名字结尾」口径。
        let extras = vec!["sublime_text.exe".to_string()];
        assert!(is_known_terminal_process_with(
            &extras,
            r"C:\Program Files\Sublime Text\sublime_text.exe"
        ));
        assert!(is_known_terminal_process_with(
            &extras,
            r"C:\SUBLIME_TEXT.EXE"
        ));
        // 没配补充名单时同样的进程不算（内置名单没有它）。
        assert!(!is_known_terminal_process(
            r"C:\Program Files\Sublime Text\sublime_text.exe"
        ));
        // 大小写差异在比对前归一。
        assert!(is_known_terminal_process_with(
            &extras,
            r"c:\program files\sublime text\SUBLIME_TEXT.EXE"
        ));
        // 空补充名单与旧行为完全一致。
        assert_eq!(
            is_known_terminal_process_with(&[], r"C:\Windows\system32\cmd.exe"),
            is_known_terminal_process(r"C:\Windows\system32\cmd.exe")
        );
    }

    #[test]
    fn strict_rules_exclude_unknown_process_windows() {
        const CWD: &str = r"E:\Work\agentbell";
        let loose = MatchRules::default();
        let strict = MatchRules {
            strict: true,
            ..Default::default()
        };

        // 记事本标题碰巧带文件夹名：宽松模式按文件夹名档算（改动前的误中现象），
        // 严格模式一律不算候选。
        let notepad = probe("agentbell 笔记 - 记事本", "notepad.exe");
        assert_eq!(match_window(&notepad, CWD), Some(MatchTier::FolderName));
        assert_eq!(
            match_window_with_rules(&notepad, CWD, &loose),
            Some(MatchTier::FolderName)
        );
        assert_eq!(match_window_with_rules(&notepad, CWD, &strict), None);

        // 严格模式对已知终端照常工作：完整路径、文件夹名、仅终端三档都在。
        let wt = probe("agentbell 笔记", r"C:\...\WindowsTerminal.exe");
        assert_eq!(
            match_window_with_rules(&wt, CWD, &strict),
            Some(MatchTier::FolderName)
        );
        let pwsh = probe("Windows PowerShell", r"C:\...\powershell.exe");
        assert_eq!(
            match_window_with_rules(&pwsh, r"E:\proj", &strict),
            Some(MatchTier::KnownTerminal)
        );

        // 补充名单让小众编辑器在严格模式下同样算已知：不配就不算。
        let strict_with_extras = MatchRules {
            strict: true,
            extra_exes: vec!["sublime_text.exe".to_string()],
        };
        let sublime = probe("agentbell - Sublime Text", r"C:\...\sublime_text.exe");
        assert_eq!(
            match_window_with_rules(&sublime, CWD, &strict_with_extras),
            Some(MatchTier::FolderName)
        );
        assert_eq!(match_window_with_rules(&sublime, CWD, &strict), None);

        // 严格规则不影响空 cwd 的判定：一律对不上。
        assert_eq!(match_window_with_rules(&pwsh, "  ", &strict), None);
    }

    #[test]
    fn pick_best_with_rules_follows_strict_and_extras() {
        let rules = MatchRules::default();
        // 不带规则的原函数与新函数在默认规则下结论一致（改动前行为不变）。
        let probes = vec![
            probe("demo - Visual Studio Code", r"C:\Code\Code.exe"),
            probe("demo 笔记 - 记事本", "notepad.exe"),
        ];
        assert_eq!(
            pick_best_window(&probes, r"E:\proj\demo"),
            Some((0, MatchTier::FolderName))
        );
        assert_eq!(
            pick_best_window_with_rules(&probes, r"E:\proj\demo", &rules),
            Some((0, MatchTier::FolderName))
        );

        // 严格模式：记事本出局，只剩已知终端。
        let strict = MatchRules {
            strict: true,
            ..Default::default()
        };
        assert_eq!(
            pick_best_window_with_rules(&probes, r"E:\proj\demo", &strict),
            Some((0, MatchTier::FolderName)),
            "已知编辑器仍按文件夹名档挑中"
        );

        // 补充名单让名单外的编辑器参与排序：严格模式下，未登记程序名的窗口
        // 即使标题含完整路径也不算候选；登记进补充名单后按完整路径挑中。
        let strict_with_extras = MatchRules {
            strict: true,
            extra_exes: vec!["sublime_text.exe".to_string()],
        };
        let outsider = vec![probe(
            "E:/proj/demo — Sublime Text",
            r"C:\Program Files\Sublime Text\sublime_text.exe",
        )];
        assert_eq!(
            pick_best_window_with_rules(&outsider, r"E:\proj\demo", &strict),
            None,
            "严格模式且名单外：不算候选"
        );
        assert_eq!(
            pick_best_window_with_rules(&outsider, r"E:\proj\demo", &strict_with_extras),
            Some((0, MatchTier::ExactPath))
        );
    }

    #[test]
    fn agent_is_terminal_first_matches_case_insensitive() {
        let list = vec!["codex".to_string(), "mybot".to_string()];
        assert!(agent_is_terminal_first("codex", &list));
        assert!(
            agent_is_terminal_first("Codex", &list),
            "大小写写歪也认得出"
        );
        assert!(agent_is_terminal_first(" codex ", &list), "首尾空白不影响");
        assert!(!agent_is_terminal_first("workbuddy", &list));
        assert!(!agent_is_terminal_first("", &list));
        // 空清单一律不命中：默认「自动」＝现状行为。
        assert!(!agent_is_terminal_first("codex", &[]));
    }
}
