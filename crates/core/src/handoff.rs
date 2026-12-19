//! 提醒卡片「点开对话」的落点解析。
//!
//! 各智能体的深链没有统一标准：有的能直接落到某一条会话（WorkBuddy、Codex），
//! 有的只能打开工作区（ZCode），有的只能把应用窗口带到前台（DSH），
//! 其余只认程序协议或项目目录。
//! 这里按「会话级 → 工作区级 → 应用级 → 目录」四档给出目标，调用方打不开就往下掉一级。
//! 纯函数，不碰进程与窗口，便于单测与后续在 CLI 侧复用。

/// 跳转落点，按精确度从高到低。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handoff {
    /// 会话级：打开后直接定位到这条对话。
    Session(String),
    /// 工作区级：打开对应项目，但停在默认界面。
    Workspace(String),
    /// 应用级：只把宿主窗口带到前台，具体停在哪条对话由宿主的记忆决定。
    App(String),
    /// 兜底：在文件管理器里打开项目目录。
    Directory(String),
}

impl Handoff {
    /// 落在哪一档。前端据此决定按钮文案（打开对话 / 打开项目 / 打开窗口 / 打开目录）。
    pub fn tier(&self) -> &'static str {
        match self {
            Handoff::Session(_) => "session",
            Handoff::Workspace(_) => "workspace",
            Handoff::App(_) => "app",
            Handoff::Directory(_) => "directory",
        }
    }

    /// 交给操作系统打开的目标：URL 协议或本地路径。
    pub fn target(&self) -> &str {
        match self {
            Handoff::Session(target)
            | Handoff::Workspace(target)
            | Handoff::App(target)
            | Handoff::Directory(target) => target,
        }
    }
}

/// 会话 ID 是否可以安全地拼进 URL。
///
/// hook 传来的 ID 由宿主生成，可信；但 MCP 的 `notify` 工具允许智能体自填
/// `session_id`，可能是任意字符串（缺省时后台还会生成 `adhoc-<agent>-<毫秒>`）。
/// 只接受「长度合理 + 仅字母数字与 `-` `_`」的标识，否则拼出来的畸形 URL 会被
/// 系统协议处理器静默丢弃，用户点了没反应，比降级到目录更难排查。
///
/// 字符集之所以不限于十六进制：各家 ID 形态并不统一。WorkBuddy 与 Codex 是纯
/// UUID，而 ZCode 是 `sess_<uuid>`（前缀 + 下划线），按旧规则会被挡下来。
/// 自造的 `adhoc-` 前缀必须继续排除——放宽字符集后它恰好落进合法集合，
/// 若不显式拦，缺 session_id 时就会拼出一条以自造 ID 结尾的死链接。
fn is_trusted_id(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    (8..=64).contains(&id.len())
        && !lower.starts_with("adhoc-")
        && !lower.starts_with("cli-")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// 校验路径是否为安全的本机绝对目录路径（拒绝控制字符、引号、前导短横线、UNC/设备路径及 URI 协议）。
pub fn is_safe_local_dir_path(cwd: &str) -> bool {
    let s = cwd.trim();
    if s.is_empty()
        || s.starts_with('-')
        || s.contains('"')
        || s.contains("://")
        || s.chars().any(|c| c.is_control())
    {
        return false;
    }
    // 拒绝 UNC/设备路径（\\server\share、//server/share、\\?\、\\.\）。
    if s.starts_with(r"\\") || s.starts_with("//") {
        return false;
    }
    let bytes = s.as_bytes();
    let is_windows_abs = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    if is_windows_abs {
        // 盘符后不允许再出现冒号（如备用数据流 NTFS ADS 或拼接协议）。
        return !s[2..].contains(':');
    }
    // Unix 绝对路径：不许含冒号（避免误把 scheme 形态当目录）。
    bytes[0] == b'/' && !s.contains(':')
}

/// 归一化待传递给外部程序的目录参数：去掉非根目录的尾随斜杠（避免 Windows `\"` 转义吞引号）。
fn normalize_launch_dir(cwd: &str) -> Option<String> {
    if !is_safe_local_dir_path(cwd) {
        return None;
    }
    let trimmed = cwd.trim();
    let bytes = trimmed.as_bytes();
    let is_windows_root = bytes.len() == 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    if is_windows_root || trimmed == "/" {
        return Some(trimmed.to_string());
    }
    let clean = trimmed.trim_end_matches(['\\', '/']);
    (!clean.is_empty()).then(|| clean.to_string())
}

/// RFC 3986 的最小百分号编码：只放行 unreserved，其余按字节转义。
/// Windows 路径里的 `\`、`:`、空格与中文都会被打码，避免查询串被截断。
fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// 从系统登记的命令行里取出程序本体。
/// 带引号的路径可以含空格（`"E:\App Dir\App.exe" -- "%1"`），否则取第一个空白分隔项。
pub fn registered_program(registered: &str) -> Option<String> {
    let registered = registered.trim();
    if registered.is_empty() {
        return None;
    }
    let program = if let Some(rest) = registered.strip_prefix('"') {
        let end = rest.find('"')?;
        &rest[..end]
    } else {
        registered.split_whitespace().next()?
    };
    (!program.is_empty()).then(|| program.to_string())
}

/// Trae 工作区落点的「程序直达」目标（仅在没有 Trae 窗口时使用）。
///
/// Trae CN 是 VS Code 系宿主，官方 `bin/trae-cn.cmd` 就是把目录交给主进程
/// （`ELECTRON_RUN_AS_NODE=1 ... cli.js %*`）。本机实测：Trae 只在 Agent
/// 窗口里运行时，该窗口没有工作区，传 `--reuse-window <目录>` 无法复用它，
/// 会另开一个 IDE 窗口；所以已在运行时 GUI 侧优先聚焦现有窗口，本函数只负责
/// 「Trae 没启动时把项目打开」。登记处命令行形如
/// `"E:\...\Trae CN.exe" "--open-url" "--" "%1"`，只取程序本体。
/// 解析不出程序路径或 cwd 含引号时返回 None，调用方退回深链。
/// Trae 工作区直达参数列表（供 `std::process::Command::args` 安全传参，不经过 shell 拼接）。
pub fn trae_direct_launch_args(registered: &str, cwd: &str) -> Option<(String, Vec<String>)> {
    let dir = normalize_launch_dir(cwd)?;
    let program = registered_program(registered)?;
    Some((program, vec!["--reuse-window".into(), dir]))
}

pub fn trae_direct_launch(registered: &str, cwd: &str) -> Option<(String, String)> {
    let dir = normalize_launch_dir(cwd)?;
    let program = registered_program(registered)?;
    Some((program, format!("--reuse-window \"{dir}\"")))
}

/// ZCode 工作区直达参数列表（供 `std::process::Command::args` 安全传参，不经过 shell 拼接）。
pub fn zcode_direct_launch_args(registered: &str, cwd: &str) -> Option<(String, Vec<String>)> {
    let dir = normalize_launch_dir(cwd)?;
    let program = registered_program(registered)?;
    Some((program, vec!["--open-workspace".into(), dir]))
}

/// ZCode 工作区落点的「程序直达」启动参数。
///
/// 深链打开项目时，ZCode 宿主对外部链接可能弹「打开外部链接工作区？」确认框；
/// 它官方的开目录开关（资源管理器右键「在ZCode中打开」登记的就是这条命令）
/// 直达不弹框，优先走它。开关需要 ZCode 本体的安装路径——系统登记处里链接
/// 规则的命令行形如 `"E:\Apps\ZCode\ZCode.exe" -- "%1"`，
/// 从中取出程序本体即可。这里只做解析与拼装，登记文本由调用方从注册表读入。
///
/// 解析不出程序路径（登记为空、格式不认识），或路径不安全时，返回 None，调用方退回深链。
pub fn zcode_direct_launch(registered: &str, cwd: &str) -> Option<(String, String)> {
    let dir = normalize_launch_dir(cwd)?;
    let program = registered_program(registered)?;
    Some((program, format!("--open-workspace \"{dir}\"")))
}

/// 解析出这次点击应该打开什么。无可用目标时返回 None（卡片不显示跳转按钮）。
///
/// 已知能力（2026-11 实测，见 README「点开对话」一节）：
/// - `workbuddy`：`workbuddy://chat/{id}`，hook 的 session_id 与 `sessions.id` 同源
/// - `codex`：`codex://threads/{id}`，官方文档声明的深链
/// - `qodercn`：`qoder-cn://chat/open?sessionId={id}`，Qoder CN 0.5.12 本机实测，
///   hook 的 session_id 与界面会话同源；协议在注册表 `HKEY_CLASSES_ROOT\\qoder-cn`
/// - `zcode`：只能到工作区。`zcode://workspace/open?path=` 是它唯一对外的链接
///   路径，主进程的深链处理是白名单式的，只认 workspace / payment / share / oauth
///   四类，其余 URL 静默丢弃；深链打开外部路径还可能弹确认框，所以 GUI 侧会优先
///   走官方 `--open-workspace` 开关（见 [`zcode_direct_launch`]），深链作后备。
///   ID 倒不是问题：hook 传来的 `sess_<uuid>` 与 `~/.zcode/cli/db/db.sqlite` 的
///   `session.id` 逐字符相同，也已实证。缺的只是会话级投递地址——上游哪天加一条
///   会话路由，在这里补一个 match 分支即可。
/// - `trae`：也只能到工作区。Trae CN 的 URI 路由表只有 `/open`（聚焦）、
///   `/side-chat`（新建带预填问题的侧边对话）、`/teleport_session`（云分享码）等，
///   没有「按本地 session_id 打开会话」的路由；hook 的 `session_id` 与界面会话
///   同源，但缺投递地址。GUI 侧优先把已在运行的 Trae 窗口带到前台（Agent
///   窗口没有工作区，`--reuse-window` 会另开新窗口），没有窗口时才用
///   [`trae_direct_launch`] 以项目目录启动；深链 `trae-cn://trae.ai-ide/open`
///   只作聚焦后备。
/// - dsh：只能到应用窗口。桌面端（dsh-tauri 0.31.7）只注册了一条深链，
///   主进程 deep_link.rs 用**精确相等**判断 dsh://open 与 dsh://open/，
///   命中就把主窗口 unminimize → show → focus；其余 URL 一律忽略（连窗口都不动），
///   所以不能拼 dsh://open/<会话 ID>——那比降级更糟，是点了完全没反应。
///   Web UI（127.0.0.1:3080）也没有 ?session= 之类路由，「按会话定位」只在
///   应用内部由系统通知点击触发（Tauri 事件 dsh://notification-clicked），
///   外部投递不进去。会话 ID 与 ~/.dsh/sessions 的目录名同源，缺的只是投递地址。
/// - 其余：退化为打开项目目录；Claude Code 的桌面端会话 ID 与 CLI session_id
///   是否同源尚未验证，先不猜，等真机确认后再加一条会话级映射。
pub fn resolve(agent: &str, session_id: &str, cwd: &str) -> Option<Handoff> {
    let agent = agent.trim().to_ascii_lowercase();
    let id = session_id.trim();
    let cwd = cwd.trim();
    let safe_cwd = is_safe_local_dir_path(cwd);

    match agent.as_str() {
        "workbuddy" if is_trusted_id(id) => {
            return Some(Handoff::Session(format!("workbuddy://chat/{id}")));
        }
        "codex" if is_trusted_id(id) => {
            return Some(Handoff::Session(format!("codex://threads/{id}")));
        }
        "qodercn" if is_trusted_id(id) => {
            return Some(Handoff::Session(format!(
                "qoder-cn://chat/open?sessionId={id}"
            )));
        }
        _ => {}
    }

    // DSH：官方深链只认 dsh://open（只聚焦窗口，不接受任何参数）。
    // 会话级地址上游还没有，这里给到应用级；深链未注册时调用方会退到目录。
    if agent == "dsh" {
        return Some(Handoff::App("dsh://open".into()));
    }

    if agent == "trae" && safe_cwd {
        return Some(Handoff::Workspace("trae-cn://trae.ai-ide/open".into()));
    }

    if agent == "zcode" && safe_cwd {
        return Some(Handoff::Workspace(format!(
            "zcode://workspace/open?path={}",
            percent_encode(cwd)
        )));
    }

    if !safe_cwd {
        return None;
    }
    Some(Handoff::Directory(cwd.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: &str = "9c43fb5b-ae4c-4f92-8836-c2d9a4fd2089";

    #[test]
    fn workbuddy_uses_session_deep_link() {
        let got = resolve("workbuddy", UUID, "E:\\project\\code\\agentbell");
        assert_eq!(
            got,
            Some(Handoff::Session(format!("workbuddy://chat/{UUID}")))
        );
        assert_eq!(got.unwrap().tier(), "session");
    }

    #[test]
    fn codex_uses_thread_deep_link() {
        let got = resolve("codex", UUID, "");
        assert_eq!(
            got,
            Some(Handoff::Session(format!("codex://threads/{UUID}")))
        );
    }

    #[test]
    fn qodercn_uses_chat_open_deep_link() {
        // 0.5.12 实测：带 IDE 风格 host 的 `aicoding.aicoding-deeplink` 会被拒，
        // 裸 `qoder-cn://chat/open?sessionId=` 能真正切到目标会话。
        let got = resolve("qodercn", UUID, "E:\\project\\code\\agentbell");
        assert_eq!(
            got,
            Some(Handoff::Session(format!(
                "qoder-cn://chat/open?sessionId={UUID}"
            )))
        );
        assert_eq!(got.unwrap().tier(), "session");
    }

    #[test]
    fn qodercn_untrusted_id_falls_back_to_directory() {
        assert_eq!(
            resolve("qodercn", "adhoc-qodercn-1763000000000", "E:\\tmp"),
            Some(Handoff::Directory("E:\\tmp".into()))
        );
    }

    #[test]
    fn untrusted_session_id_falls_back_to_directory() {
        // 后台在 payload 缺 session_id 时会造 adhoc 标识：不能拼进 URL。
        let got = resolve("workbuddy", "adhoc-workbuddy-1763000000000", "E:\\tmp");
        assert_eq!(got, Some(Handoff::Directory("E:\\tmp".into())));
    }

    #[test]
    fn zcode_session_id_passes_validator_but_stays_workspace() {
        // ZCode 的 ID 形如 `sess_<uuid>`，旧规则（仅十六进制与短横线）会把它挡下。
        // 放宽后应当能通过校验；但它没有会话级路由，落点仍只能是工作区。
        const ZID: &str = "sess_d2e73c54-2b6b-475a-bf26-54eec234a750";
        assert!(is_trusted_id(ZID), "sess_ 前缀的 ID 应通过校验");
        assert_eq!(
            resolve("zcode", ZID, "E:\\proj").map(|h| h.tier()),
            Some("workspace")
        );
    }

    #[test]
    fn synthetic_and_malformed_ids_are_rejected() {
        // 自造的 adhoc 标识在放宽字符集后恰好落进合法集合，必须靠前缀显式排除。
        assert!(!is_trusted_id("adhoc-workbuddy-1763000000000"));
        for bad in ["", "short", "../../etc", "a b c d e", "%2e%2e%2fpasswd"] {
            assert!(!is_trusted_id(bad), "不应接受: {bad:?}");
        }
    }

    #[test]
    fn zcode_only_reaches_workspace_and_encodes_path() {
        let got = resolve("zcode", UUID, "E:\\项目 甲\\demo");
        let Some(Handoff::Workspace(uri)) = got.clone() else {
            panic!("expected workspace handoff, got {got:?}");
        };
        assert!(uri.starts_with("zcode://workspace/open?path="));
        assert!(uri.contains("%5C"), "反斜杠应被打码: {uri}");
        assert!(uri.contains("%20"), "空格应被打码: {uri}");
        assert!(!uri.contains('\\'), "不应残留原始反斜杠: {uri}");
    }

    #[test]
    fn unknown_agent_opens_directory() {
        assert_eq!(
            resolve("claudecode", UUID, "E:\\repo"),
            Some(Handoff::Directory("E:\\repo".into()))
        );
    }

    #[test]
    fn nothing_to_open_when_no_cwd_and_no_deep_link() {
        assert_eq!(resolve("claudecode", UUID, ""), None);
        assert_eq!(resolve("agentbell", "test", ""), None);
    }

    #[test]
    fn zcode_direct_launch_parses_registered_command() {
        // 注册表 HKCR\zcode\shell\open\command 形态的示例值（同真实登记的引号写法）。
        let (program, args) = zcode_direct_launch(
            r#""E:\Apps\ZCode\ZCode.exe" -- "%1""#,
            "E:\\Work\\agentbell",
        )
        .unwrap();
        assert_eq!(program, "E:\\Apps\\ZCode\\ZCode.exe");
        assert_eq!(args, r#"--open-workspace "E:\Work\agentbell""#);
    }

    #[test]
    fn zcode_direct_launch_handles_unquoted_and_spaced_paths() {
        // 未加引号的登记（安装路径不含空格的老形态）也能取到程序本体。
        let (program, _) = zcode_direct_launch(r#"C:\Tools\ZCode.exe -- "%1""#, "E:\\a b").unwrap();
        assert_eq!(program, "C:\\Tools\\ZCode.exe");
        // 带引号的路径可以含空格。
        let (program, args) =
            zcode_direct_launch(r#""E:\App Dir\ZCode.exe" -- "%1""#, "E:\\x").unwrap();
        assert_eq!(program, "E:\\App Dir\\ZCode.exe");
        assert!(args.contains(r#""E:\x""#));
    }

    #[test]
    fn zcode_direct_launch_rejects_bad_input() {
        assert_eq!(zcode_direct_launch("", "E:\\x"), None);
        assert_eq!(zcode_direct_launch(r#""E:\ZCode.exe" -- "%1""#, ""), None);
        // 引号会把参数串截断，宁可退回深链也不传坏参数。
        assert_eq!(
            zcode_direct_launch(r#""E:\ZCode.exe" -- "%1""#, r#"E:\we"ird"#),
            None
        );
    }

    #[test]
    fn trae_reaches_workspace_only() {
        // Trae CN 的 URI 路由没有会话级地址，有 cwd 时落点是工作区（按钮「打开项目」）。
        let got = resolve("trae", "6afa6483a6785b02f190d3e9", "E:\\Work\\agentbell");
        assert_eq!(
            got,
            Some(Handoff::Workspace("trae-cn://trae.ai-ide/open".into()))
        );
        assert_eq!(got.unwrap().tier(), "workspace");
        // 没有 cwd 时不拼死链接，退到目录兜底（此处无目录则不显示按钮）。
        assert_eq!(resolve("trae", "s1", ""), None);
    }

    #[test]
    fn trae_direct_launch_passes_cwd_to_registered_program() {
        // 注册表 HKCR\trae-cn\shell\open\command 形态的示例值（同真实登记的引号写法）。
        let (program, args) = trae_direct_launch(
            r#""E:\Apps\Trae CN\Trae CN.exe" "--open-url" "--" "%1""#,
            "E:\\Work\\agentbell",
        )
        .unwrap();
        assert_eq!(program, r"E:\Apps\Trae CN\Trae CN.exe");
        assert_eq!(args, r#"--reuse-window "E:\Work\agentbell""#);
    }

    #[test]
    fn trae_direct_launch_rejects_bad_input() {
        assert_eq!(trae_direct_launch("", "E:\\x"), None);
        assert_eq!(trae_direct_launch(r#""E:\Trae CN.exe" -- "%1""#, ""), None);
        assert_eq!(
            trae_direct_launch(r#""E:\Trae CN.exe" -- "%1""#, r#"E:\we"ird"#),
            None
        );
    }

    #[test]
    fn dsh_reaches_app_window_only() {
        // 桌面端 deep_link.rs 用精确相等判断 dsh://open，带会话 ID 会被静默忽略，
        // 所以落点是应用级：把 DSH 窗口带到前台，进去停在哪条对话由它自己决定。
        let got = resolve("dsh", UUID, "E:\\project\\code\\agentbell");
        assert_eq!(got, Some(Handoff::App("dsh://open".into())));
        assert_eq!(got.unwrap().tier(), "app");
    }

    #[test]
    fn dsh_opens_app_even_without_cwd() {
        // 没有 cwd 也能打开窗口：深链不依赖项目目录。
        assert_eq!(
            resolve("dsh", "", ""),
            Some(Handoff::App("dsh://open".into()))
        );
    }

    #[test]
    fn percent_encode_leaves_unreserved_only() {
        assert_eq!(percent_encode("aZ09-_.~"), "aZ09-_.~");
        assert_eq!(percent_encode("中"), "%E4%B8%AD");
    }

    #[test]
    fn unsafe_cwd_and_flag_injection_are_rejected() {
        for bad in [
            "calc.exe",
            "--gpu-launcher=calc.exe",
            r"\\attacker\share\evil.exe",
            r"\\?\C:\Windows\System32",
            "ms-msdt:/id PCWDiagnostic",
            "https://example.com",
            "E:\\proj\0bad",
            "E:\\proj:stream",
            "relative/path",
        ] {
            assert!(!is_safe_local_dir_path(bad), "应拒绝不安全路径: {bad:?}");
            assert_eq!(
                resolve("claudecode", UUID, bad),
                None,
                "不应回 Directory: {bad:?}"
            );
            assert_eq!(
                trae_direct_launch_args(r#""E:\Trae CN.exe" -- "%1""#, bad),
                None,
                "trae 直达不应放行: {bad:?}"
            );
            assert_eq!(
                zcode_direct_launch_args(r#""E:\ZCode.exe" -- "%1""#, bad),
                None,
                "zcode 直达不应放行: {bad:?}"
            );
        }
        assert!(is_safe_local_dir_path(r"E:\Work\agentbell\"));
        assert!(is_safe_local_dir_path("/home/dev/agentbell"));
        // 尾随反斜杠会被去掉（非盘符根），防止 Windows 命令行转义吞引号。
        let (_, args) =
            zcode_direct_launch_args(r#""E:\ZCode.exe" -- "%1""#, r"E:\Work\agentbell\").unwrap();
        assert_eq!(args, vec!["--open-workspace", r"E:\Work\agentbell"]);
        // CLI 自造会话 ID 与大写助手名也正确处理。
        assert!(!is_trusted_id("cli-1763000000000"));
        assert!(!is_trusted_id("ADHOC-workbuddy-1234"));
        assert_eq!(
            resolve("WorkBuddy", "cli-1763000000000", r"E:\Work\demo"),
            Some(Handoff::Directory(r"E:\Work\demo".into()))
        );
        assert_eq!(
            resolve("WorkBuddy", UUID, r"E:\Work\demo"),
            Some(Handoff::Session(format!("workbuddy://chat/{UUID}")))
        );
    }
}
