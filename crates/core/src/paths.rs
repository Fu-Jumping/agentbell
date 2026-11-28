use sha2::{Digest, Sha256};
use std::path::PathBuf;

fn user_hash() -> String {
    let user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "unknown".into());
    let mut hasher = Sha256::new();
    hasher.update(user.as_bytes());
    let digest = hasher.finalize();
    digest[..8]
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect::<String>()
}

/// 用户主目录（Windows 用 USERPROFILE，其余平台用 HOME）。
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

/// 数据目录：
/// - Windows：%LOCALAPPDATA%\AgentBell
/// - macOS：~/Library/Application Support/AgentBell
/// - Linux：$XDG_DATA_HOME/agentbell（缺省 ~/.local/share/agentbell）
#[cfg(windows)]
pub fn data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("AgentBell")
}

#[cfg(not(windows))]
pub fn data_dir() -> PathBuf {
    if let Some(home) = home_dir() {
        #[cfg(target_os = "macos")]
        {
            return home.join("Library").join("Application Support").join("AgentBell");
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
                if !xdg.is_empty() {
                    return PathBuf::from(xdg).join("agentbell");
                }
            }
            return home.join(".local").join("share").join("agentbell");
        }
    }
    std::env::temp_dir().join("agentbell")
}

pub fn spool_dir() -> PathBuf {
    data_dir().join("spool")
}

pub fn sessions_dir() -> PathBuf {
    data_dir().join("sessions")
}

pub fn logs_dir() -> PathBuf {
    data_dir().join("logs")
}

/// 提醒历史目录（4.6）：提醒留底文件所在的独立目录，与诊断流水账（logs/）
/// 分开存放。文件按「每行一条完整提醒记录」写入，方便按时间、按助手筛选。
pub fn history_dir() -> PathBuf {
    data_dir().join("history")
}

/// 安装目录：
/// - Windows：%LOCALAPPDATA%\Programs\AgentBell（用户级，无需管理员）
/// - 其余平台：数据目录下的 bin/
#[cfg(windows)]
pub fn install_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Programs").join("AgentBell")
}

#[cfg(not(windows))]
pub fn install_dir() -> PathBuf {
    data_dir().join("bin")
}

/// 接入备份目录（1.3 第 12 条「接入安全网」）：install 改动任何助手配置文件
/// 之前，先把原文件按助手分目录备份到这里（backups/<助手>/<原文件名>），
/// uninstall 时一键还原。同一文件重复安装只覆盖保留最近一次。
pub fn backups_dir() -> PathBuf {
    data_dir().join("backups")
}

pub fn ensure_dirs() -> std::io::Result<()> {
    for dir in [
        data_dir(),
        spool_dir(),
        sessions_dir(),
        logs_dir(),
        history_dir(),
        backups_dir(),
    ] {
        std::fs::create_dir_all(dir)?;
    }
    Ok(())
}

// ---- 通信端点 ----

/// Windows 命名管道名（按用户区分，避免多用户冲突）。
#[cfg(windows)]
pub fn pipe_name() -> String {
    format!(r"\\.\pipe\agentbell.v1.{}", user_hash())
}

/// Unix 域套接字路径（按用户区分）。
#[cfg(unix)]
pub fn socket_path() -> PathBuf {
    data_dir().join(format!("agentbell.{}.sock", user_hash()))
}

// ---- 单实例标记 ----

/// Windows 互斥量名。
#[cfg(windows)]
pub fn instance_name() -> String {
    format!(r"Local\AgentBell.Instance.{}", user_hash())
}

/// Unix 单实例锁文件。
#[cfg(unix)]
pub fn lock_path() -> PathBuf {
    data_dir().join(format!("agentbell.{}.lock", user_hash()))
}

// ---- 可执行文件名 ----

/// 后台托盘程序的文件名（Windows 带 .exe）。
pub fn daemon_exe_name() -> &'static str {
    if cfg!(windows) {
        "agentbell.exe"
    } else {
        "agentbell"
    }
}

/// 命令行工具的文件名。
pub fn cli_exe_name() -> &'static str {
    if cfg!(windows) {
        "agentbell-cli.exe"
    } else {
        "agentbell-cli"
    }
}

/// MCP 服务的文件名。
pub fn mcp_exe_name() -> &'static str {
    if cfg!(windows) {
        "agentbell-mcp.exe"
    } else {
        "agentbell-mcp"
    }
}

/// setup 时需要复制到安装目录的全部程序。
pub fn exe_names() -> [&'static str; 3] {
    [daemon_exe_name(), cli_exe_name(), mcp_exe_name()]
}

/// hook/插件引用 agentbell-cli 时的来源：
/// 优先用已安装的 release 程序，避免把编译临时目录写进配置后被清理。
pub fn cli_source() -> std::io::Result<PathBuf> {
    let installed = install_dir().join(cli_exe_name());
    if installed.exists() {
        return Ok(installed);
    }
    std::env::current_exe()
}

/// Trae CN 用户级配置目录（hooks.json 与 skills 都在这里）。
pub fn trae_dir() -> Option<PathBuf> {
    home_dir().map(|home| home.join(".trae-cn"))
}

pub fn zcode_cli_dir() -> Option<PathBuf> {
    home_dir().map(|home| home.join(".zcode").join("cli")).filter(|dir| dir.exists())
}

/// ZCode 用户级技能目录（自动发现，无需登记）。
pub fn zcode_skill_dir() -> Option<PathBuf> {
    home_dir().map(|home| home.join(".zcode").join("skills"))
}
