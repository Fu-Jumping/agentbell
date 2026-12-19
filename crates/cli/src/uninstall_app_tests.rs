//! 自动检查：卸载整个软件的计划纯函数。
//!
//! 只测纯函数：不读盘、不碰注册表、不执行任何删除。规格列出的四种情形
//! 各占一条，另补几条边界（指向本目录但带引号/大小写不同、没登记自启、
//! 从别的目录运行）。

#[cfg(windows)]
use crate::parse_autostart_value;
use crate::{
    entries_to_delete_now, late_cleanup_script, plan_uninstall_app, AutostartState, Cli,
    UninstallAppAction, UninstallAppInput,
};
use clap::CommandFactory;
use std::path::PathBuf;

/// 统一的示例安装目录（不是本机真实路径）。
const INSTALL_DIR: &str = r"C:\Users\alice\AppData\Local\Programs\AgentBell";
const DAEMON: &str = "agentbell.exe";
const CLI: &str = "agentbell-cli.exe";

fn input(
    current_exe: Option<PathBuf>,
    autostart_value: Option<&str>,
    yes: bool,
    purge_data: bool,
    has_backups: bool,
) -> UninstallAppInput {
    UninstallAppInput {
        install_dir: PathBuf::from(INSTALL_DIR),
        current_exe,
        autostart_value: autostart_value.map(|v| v.to_string()),
        yes,
        purge_data,
        has_backups,
    }
}

/// 情形 1：开机自启登记指向别处时不删（动作清单里没有 RemoveAutostart，状态为保留）。
#[test]
fn autostart_pointing_elsewhere_is_kept() {
    let elsewhere = r"D:\Other\AgentBell\agentbell.exe";
    let decision = plan_uninstall_app(&input(None, Some(elsewhere), true, false, false));
    assert_eq!(decision.autostart, AutostartState::Kept);
    assert!(
        !decision
            .actions
            .iter()
            .any(|a| matches!(a, UninstallAppAction::RemoveAutostart)),
        "自启指向别处时不得出现在删除动作里"
    );
    // 引号与正反斜杠混用、exe 大小写不同，也仍然算「指向别处」。
    let decision = plan_uninstall_app(&input(
        None,
        Some("\"d:/other/agentbell/AGENTBELL.EXE\""),
        true,
        false,
        false,
    ));
    assert_eq!(decision.autostart, AutostartState::Kept);
}

/// 情形 1 的反面：登记指向本次要删的安装目录里的 agentbell.exe（含引号/大小写差异）
/// 时才删；没登记视为无需处理。
#[test]
fn autostart_pointing_here_is_removed() {
    let decision = plan_uninstall_app(&input(
        None,
        Some(&format!("{INSTALL_DIR}\\{DAEMON}")),
        true,
        false,
        false,
    ));
    assert_eq!(decision.autostart, AutostartState::Remove);
    assert!(decision
        .actions
        .iter()
        .any(|a| matches!(a, UninstallAppAction::RemoveAutostart)));
    let quoted = format!("\"{INSTALL_DIR}\\AGENTBELL.EXE\"");
    let decision = plan_uninstall_app(&input(None, Some(&quoted), true, false, false));
    assert_eq!(decision.autostart, AutostartState::Remove);
    let decision = plan_uninstall_app(&input(None, None, true, false, false));
    assert_eq!(decision.autostart, AutostartState::Absent);
    assert!(!decision
        .actions
        .iter()
        .any(|a| matches!(a, UninstallAppAction::RemoveAutostart)));
}

/// 情形 2：数据目录还有接入备份时拒绝 purge（没有 DeleteDataDir，purge_refused=true）。
#[test]
fn purge_is_refused_when_backups_remain() {
    let decision = plan_uninstall_app(&input(None, None, true, true, true));
    assert!(decision.purge_refused);
    assert!(
        !decision
            .actions
            .iter()
            .any(|a| matches!(a, UninstallAppAction::DeleteDataDir)),
        "有备份时不得删除数据目录"
    );
    // 没有备份时 --purge-data 才会列入删除数据目录。
    let decision = plan_uninstall_app(&input(None, None, true, true, false));
    assert!(!decision.purge_refused);
    assert!(decision
        .actions
        .iter()
        .any(|a| matches!(a, UninstallAppAction::DeleteDataDir)));
}

/// 情形 3：从安装目录运行时计划里有自我改名（RenameSelf + 收尾文件路径）。
#[test]
fn running_from_install_dir_renames_self() {
    let exe = PathBuf::from(format!("{INSTALL_DIR}\\{CLI}"));
    let decision = plan_uninstall_app(&input(Some(exe), None, true, false, false));
    let expected_name = format!("{CLI}.old");
    let renamed = decision.actions.iter().any(
        |a| matches!(a, UninstallAppAction::RenameSelf { to_name } if to_name == &expected_name),
    );
    assert!(renamed, "从安装目录运行时计划里必须有自我改名");
    let leftover_ok = decision.actions.iter().any(|a| match a {
        UninstallAppAction::DeleteInstallDir { leftover } => {
            leftover.as_deref() == Some(&expected_name)
        }
        _ => false,
    });
    assert!(
        leftover_ok,
        "删除安装目录的动作要带上本程序改名后的收尾文件"
    );
}

/// 情形 3 的反面：从别的目录（如 target\release）运行时没有自我改名，直接删。
#[test]
fn running_elsewhere_deletes_without_rename() {
    let exe = PathBuf::from(r"E:\Apps\agentbell\target\release\agentbell-cli.exe");
    let decision = plan_uninstall_app(&input(Some(exe), None, true, false, false));
    assert!(
        !decision
            .actions
            .iter()
            .any(|a| matches!(a, UninstallAppAction::RenameSelf { .. })),
        "不在安装目录运行时不得改名"
    );
    assert!(decision
        .actions
        .iter()
        .any(|a| matches!(a, UninstallAppAction::DeleteInstallDir { leftover: None })));
}

/// StopBridges（结束对话接入小进程）总是列入计划：排在 StopDaemon 之后、删除安装目录之前。
#[test]
fn stop_bridges_is_scheduled_after_daemon_before_delete() {
    let decision = plan_uninstall_app(&input(None, None, true, false, false));
    let stop_daemon = decision
        .actions
        .iter()
        .position(|a| matches!(a, UninstallAppAction::StopDaemon))
        .expect("StopDaemon 必须在计划里");
    let stop_bridges = decision
        .actions
        .iter()
        .position(|a| matches!(a, UninstallAppAction::StopBridges))
        .expect("StopBridges 必须在计划里");
    let delete_dir = decision
        .actions
        .iter()
        .position(|a| matches!(a, UninstallAppAction::DeleteInstallDir { .. }))
        .expect("删除安装目录必须在计划里");
    assert!(
        stop_daemon < stop_bridges && stop_bridges < delete_dir,
        "StopBridges 要排在 StopDaemon 之后、删除安装目录之前：{:?}",
        decision.actions
    );
}

/// 当场删除清单：只跳过本程序改名让出的收尾文件（大小写不敏感），其余条目全部要删。
#[test]
fn entries_to_delete_now_skips_only_leftover() {
    let entries = vec![
        "agentbell.exe".to_string(),
        "agentbell-mcp.exe".to_string(),
        "agentbell-cli.exe.old".to_string(),
        ".agentbell-backup-zcode".to_string(),
        "plugins".to_string(),
    ];
    let expect_rest = vec![
        "agentbell.exe".to_string(),
        "agentbell-mcp.exe".to_string(),
        ".agentbell-backup-zcode".to_string(),
        "plugins".to_string(),
    ];
    assert_eq!(
        entries_to_delete_now(&entries, "agentbell-cli.exe.old"),
        expect_rest
    );
    // 大小写不同也算同一个收尾文件，照样跳过。
    assert_eq!(
        entries_to_delete_now(&entries, "AGENTBELL-CLI.EXE.OLD"),
        expect_rest
    );
}

/// 收尾命令文本：两个路径都要带双引号；rmdir 不带 /s（目录非空时不强删残留）。
#[test]
fn late_cleanup_script_quotes_paths_and_omits_s_flag() {
    let dir = PathBuf::from(r"C:\Users\alice\AppData\Local\Programs\AgentBell");
    let leftover = dir.join("agentbell-cli.exe.old");
    let script = late_cleanup_script(&leftover, &dir);
    assert!(
        script.contains(&format!("del /f /q \"{}\"", leftover.display())),
        "del 的路径必须带双引号：{script}"
    );
    assert!(
        script.contains(&format!("rmdir /q \"{}\"", dir.display())),
        "rmdir 的路径必须带双引号：{script}"
    );
    assert!(!script.contains("rmdir /s"), "rmdir 不得带 /s：{script}");
}

/// 情形 4：不带 --yes 时动作清单为空（只出计划），带了 --yes 才列动作。
/// 计划本身仍要如实：从安装目录运行时 renames_self 不受 --yes 影响。
#[test]
fn no_yes_means_empty_action_list() {
    let exe = PathBuf::from(format!("{INSTALL_DIR}\\{CLI}"));
    let autostart = format!("{INSTALL_DIR}\\{DAEMON}");
    let decision = plan_uninstall_app(&input(
        Some(exe.clone()),
        Some(&autostart),
        false,
        true,
        true,
    ));
    assert!(
        decision.actions.is_empty(),
        "不带 --yes 时动作清单必须为空：{:?}",
        decision.actions
    );
    assert!(
        decision.renames_self,
        "不带 --yes 时计划仍应指出需要自我改名"
    );
    // 同样的输入带上 --yes：清单不为空。
    let decision = plan_uninstall_app(&input(Some(exe), Some(&autostart), true, true, true));
    assert!(!decision.actions.is_empty());
    assert!(decision.renames_self);
}

/// 子命令名确实是短横线小写的 uninstall-app，且带 --dry-run / --yes / --purge-data 三个参数。
/// 通过 clap 的解析结构核对，不需要真的运行程序。
#[test]
fn subcommand_is_named_uninstall_app_with_three_flags() {
    let root = Cli::command();
    let cmd = root
        .find_subcommand("uninstall-app")
        .expect("uninstall-app 子命令存在");
    let args: Vec<&str> = cmd.get_arguments().map(|a| a.get_id().as_str()).collect();
    for flag in ["dry_run", "yes", "purge_data"] {
        assert!(
            args.contains(&flag),
            "uninstall-app 缺参数 {flag}：{args:?}"
        );
    }
}

/// 解析 reg query 输出：只认整词为 AgentBell 的那一行；相邻值名不误匹配；没值返回 None。
#[cfg(windows)]
#[test]
fn autostart_output_parses_only_exact_agentbell_line() {
    let exe = r"C:\Users\alice\AppData\Local\Programs\AgentBell\agentbell.exe";
    let normal = format!(
        "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\r\n    AgentBell    REG_SZ    {exe}\r\n"
    );
    assert_eq!(parse_autostart_value(&normal), Some(exe.to_string()));
    let neighbour = "    AgentBellBackup    REG_SZ    D:\\somewhere\\agentbell.exe";
    assert_eq!(parse_autostart_value(neighbour), None);
    let no_value = "\r\nThe system was unable to find the specified registry key or value.\r\n";
    assert_eq!(parse_autostart_value(no_value), None);
    // 值本身含空格也完整取回。
    let spaced = "    AgentBell    REG_SZ    C:\\Program Files\\AgentBell\\agentbell.exe";
    assert_eq!(
        parse_autostart_value(spaced),
        Some(r"C:\Program Files\AgentBell\agentbell.exe".to_string())
    );
}
