use agentbell_core::event::{agent_display_name, Event};
use agentbell_core::i18n::Lang;
use agentbell_core::{ipc, mapping, paths, session, usage, util};
use chrono::TimeZone;
use clap::{Parser, Subcommand};
use i18n_cli::{tr, trf, CliKey};
use agentbell_core::lang_pref::lang;
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

mod codex_health;
mod i18n_cli;
mod integrations;

#[cfg(test)]
mod i18n_audit;

#[cfg(test)]
mod skill_md_tests;

#[cfg(test)]
mod uninstall_app_tests;

/// 技能包内嵌进程序：安装时不依赖源码目录是否存在。
/// 中英两份：zh_cn / zh_tw 写中文那份，en / ja / es 写英文那份。
/// 用 static 而不是 const：const 会在每个使用点内联一份字面量副本，指针比对会失效。
static SKILL_MD_ZH: &str = include_str!("../../../skills/agentbell-notify/SKILL.zh-CN.md");
static SKILL_MD_EN: &str = include_str!("../../../skills/agentbell-notify/SKILL.md");

/// 纯函数：语言 → 该写入的技能说明（中文或英文），只做映射，不读盘不碰注册表。
fn skill_markdown_for(lang: Lang) -> &'static str {
    match lang {
        Lang::ZhCn | Lang::ZhTw => SKILL_MD_ZH,
        Lang::En | Lang::Ja | Lang::Es => SKILL_MD_EN,
    }
}

/// 薄封装：按本次运行语言取技能说明（语言怎么定见 lang_pref）。
fn skill_markdown() -> &'static str {
    skill_markdown_for(lang())
}

/// 帮助与说明文字按本次运行的语言取词（语言怎么定见 lang_pref）。
/// 命令行解析库自带的样架字样（Usage / Commands / Options / Print help）是英文，不在词典里。
#[derive(Parser)]
#[command(name = "agentbell-cli", version, about = tr(CliKey::HelpAbout))]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    #[command(about = tr(CliKey::HelpCmdHook))]
    Hook {
        #[arg(long)]
        agent: String,
        /// prompt | stop | permission | error | notify
        #[arg(long)]
        event: String,
        #[arg(long, help = tr(CliKey::HelpHookDumpStdin))]
        dump_stdin: bool,
        /// 安装器写入的托管标记，执行时忽略
        #[arg(long, hide = true)]
        managed_by: Option<String>,
    },
    #[command(about = tr(CliKey::HelpCmdNotify))]
    Notify {
        #[arg(long, default_value = "generic")]
        agent: String,
        #[arg(long, default_value = "completed")]
        event: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        message: Option<String>,
        #[arg(long)]
        session_id: Option<String>,
        #[arg(long)]
        cwd: Option<String>,
    },
    #[command(about = tr(CliKey::HelpCmdInstall))]
    Install {
        #[arg(long)]
        agent: String,
        #[arg(long)]
        dry_run: bool,
        #[arg(long, help = tr(CliKey::HelpInstallDumpStdin))]
        dump_stdin: bool,
    },
    #[command(about = tr(CliKey::HelpCmdUninstall))]
    Uninstall {
        #[arg(long)]
        agent: String,
        #[arg(long, help = tr(CliKey::HelpDryRun))]
        dry_run: bool,
    },
    #[command(about = tr(CliKey::HelpCmdUninstallApp))]
    UninstallApp {
        #[arg(long, help = tr(CliKey::HelpDryRun))]
        dry_run: bool,
        #[arg(long, help = tr(CliKey::HelpUninstallAppYes))]
        yes: bool,
        #[arg(long, help = tr(CliKey::HelpUninstallAppPurgeData))]
        purge_data: bool,
    },
    #[command(about = tr(CliKey::HelpCmdSetup))]
    Setup {
        #[arg(long, help = tr(CliKey::HelpSetupNoAutostart))]
        no_autostart: bool,
    },
    #[command(about = tr(CliKey::HelpCmdDoctor))]
    Doctor {
        #[arg(long)]
        json: bool,
    },
    #[command(about = tr(CliKey::HelpCmdStatus))]
    Status,
    #[command(about = tr(CliKey::HelpCmdUsage))]
    Usage {
        #[arg(long, help = tr(CliKey::HelpUsageJson))]
        json: bool,
    },
    #[command(about = tr(CliKey::HelpCmdAck))]
    Ack,
    #[command(about = tr(CliKey::HelpCmdList))]
    List,
    #[command(about = tr(CliKey::HelpCmdOpen))]
    Open {
        #[arg(help = tr(CliKey::HelpOpenView))]
        view: Option<String>,
        #[arg(help = tr(CliKey::HelpOpenTab))]
        tab: Option<String>,
    },
    #[command(about = tr(CliKey::HelpCmdAckOne))]
    AckOne {
        #[arg(long)]
        id: String,
    },
    #[command(about = tr(CliKey::HelpCmdMute))]
    Mute {
        #[arg(long)]
        minutes: Option<u64>,
    },
    #[command(about = tr(CliKey::HelpCmdUnmute))]
    Unmute,
    #[command(about = tr(CliKey::HelpCmdQuit))]
    Quit,
}

fn main() {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Hook {
            agent,
            event,
            dump_stdin,
            managed_by: _,
        } => {
            run_hook(&agent, &event, dump_stdin);
            std::process::exit(0);
        }
        Cmd::Notify {
            agent,
            event,
            title,
            message,
            session_id,
            cwd,
        } => {
            let mut ev = Event::new(&agent, &event, "cli");
            ev.session_id = session_id.or_else(|| Some(format!("cli-{}", chrono::Local::now().timestamp())));
            ev.title_hint = title.or_else(|| cwd.as_deref().map(util::project_name));
            ev.cwd = cwd;
            ev.message = message.map(|m| util::truncate(&util::clean_text(&m), 200));
            ev.pid = Some(std::process::id());
            let result = deliver(ev);
            println!("{}", serde_json::to_string_pretty(&result).unwrap_or_default());
        }
        Cmd::Install {
            agent,
            dry_run,
            dump_stdin,
        } => match install(&agent, dry_run, dump_stdin) {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => {
                eprintln!("{}", trf(CliKey::ErrInstallFailed, &[&e.to_string()]));
                std::process::exit(1);
            }
        },
        Cmd::Uninstall { agent, dry_run } => match uninstall(&agent, dry_run) {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => {
                eprintln!("{}", trf(CliKey::ErrUninstallFailed, &[&e.to_string()]));
                std::process::exit(1);
            }
        },
        Cmd::UninstallApp {
            dry_run,
            yes,
            purge_data,
        } => match run_uninstall_app(dry_run, yes, purge_data) {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => {
                eprintln!("{}", trf(CliKey::ErrUninstallFailed, &[&e]));
                std::process::exit(1);
            }
        },
        Cmd::Setup { no_autostart } => match setup(no_autostart) {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => {
                eprintln!("{}", trf(CliKey::ErrSetupFailed, &[&e.to_string()]));
                std::process::exit(1);
            }
        },
        Cmd::Doctor { json: as_json } => {
            let report = doctor();
            if as_json {
                println!("{}", serde_json::to_string_pretty(&report).unwrap_or_default());
            } else {
                print_doctor(&report);
            }
        }
        Cmd::Ack => match runtime().block_on(ipc::send_command("ack", json!({}))) {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => {
                eprintln!("{}", trf(CliKey::ErrDaemonUnreachable, &[&e.to_string()]));
                std::process::exit(1);
            }
        },
        Cmd::List => match runtime().block_on(ipc::send_command("list", json!({}))) {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => {
                eprintln!("{}", trf(CliKey::ErrDaemonUnreachable, &[&e.to_string()]));
                std::process::exit(1);
            }
        },
        // 三区工作台：open 子命令打开主界面并落到指定视图/页签；页签可选，
        // 只在 list 视图下有意义（其他视图忽略）。
        Cmd::Open { view, tab } => {
            let payload = json!({ "view": view, "tab": tab });
            match runtime().block_on(ipc::send_command("open", payload)) {
                Ok(v) => {
                    println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
                    let ok = v.get("ok").and_then(|o| o.as_bool()).unwrap_or(false);
                    if !ok {
                        std::process::exit(1);
                    }
                }
                Err(e) => {
                    eprintln!("{}", trf(CliKey::ErrDaemonUnreachable, &[&e.to_string()]));
                    std::process::exit(1);
                }
            }
        }
        Cmd::AckOne { id } => {
            match runtime().block_on(ipc::send_command("ack_one", json!({ "target_id": id }))) {
                Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
                Err(e) => {
                    eprintln!("{}", trf(CliKey::ErrDaemonUnreachable, &[&e.to_string()]));
                    std::process::exit(1);
                }
            }
        }
        Cmd::Mute { minutes } => {
            let payload = json!({ "minutes": minutes });
            match runtime().block_on(ipc::send_command("mute", payload)) {
                Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
                Err(e) => {
                    eprintln!("{}", trf(CliKey::ErrDaemonUnreachable, &[&e.to_string()]));
                    std::process::exit(1);
                }
            }
        }
        Cmd::Unmute => match runtime().block_on(ipc::send_command("unmute", json!({}))) {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => {
                eprintln!("{}", trf(CliKey::ErrDaemonUnreachable, &[&e.to_string()]));
                std::process::exit(1);
            }
        },
        Cmd::Quit => match runtime().block_on(ipc::send_command("quit", json!({}))) {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => eprintln!("{}", trf(CliKey::ErrDaemonNotRunning, &[&e.to_string()])),
        },
        Cmd::Status => match runtime().block_on(ipc::send_command("status", json!({}))) {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => {
                eprintln!("{}", trf(CliKey::ErrDaemonUnreachable, &[&e.to_string()]));
                std::process::exit(1);
            }
        },
        Cmd::Usage { json: as_json } => {
            let Some(dir) = agentbell_core::usage::codex_sessions_dir() else {
                eprintln!("{}", tr(CliKey::ErrUsageNoSessionsDir));
                std::process::exit(1);
            };
            let now = chrono::Utc::now().timestamp();
            match agentbell_core::usage::scan_codex_quota(&dir) {
                Some(snapshot) if !as_json => print_usage_summary(&snapshot, now),
                Some(snapshot) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "agent": snapshot.agent,
                            "observed_at": snapshot.observed_at,
                            "windows": snapshot.windows.iter().map(|w| serde_json::json!({
                                "label": w.label,
                                "window_minutes": w.window_minutes,
                                "used_percent": w.used_percent,
                                "remaining_percent": agentbell_core::usage::remaining_percent(w, now),
                                "resets_at": w.resets_at,
                                "resets_at_iso": chrono::Local
                                    .timestamp_opt(w.resets_at, 0)
                                    .single()
                                    .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, false))
                                    .unwrap_or_default(),
                            })).collect::<Vec<_>>(),
                        }))
                        .unwrap_or_default()
                    );
                }
                None => {
                    eprintln!("{}", tr(CliKey::ErrUsageNoSnapshot));
                    std::process::exit(1);
                }
            }
        }
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime")
}

/// 「usage」子命令的人类可读输出：每个窗口一行已用/剩余/倒计时/重置时刻。
fn print_usage_summary(snapshot: &usage::QuotaSnapshot, now_unix: i64) {
    // 快照时间转成本地时间展示（会话文件里存的是带时区的 UTC 时刻）。
    let observed = chrono::DateTime::parse_from_rfc3339(&snapshot.observed_at)
        .map(|t| t.with_timezone(&chrono::Local).format("%m-%d %H:%M").to_string())
        .unwrap_or_else(|_| snapshot.observed_at.clone());
    let observed = if observed.is_empty() {
        tr(CliKey::UsageSnapshotTimeUnknown).to_string()
    } else {
        trf(CliKey::UsageSnapshotTime, &[&observed])
    };
    println!("{}", trf(CliKey::UsageTitle, &[&observed]));
    for window in &snapshot.windows {
        let remaining = usage::remaining_percent(window, now_unix);
        let exact = chrono::Local
            .timestamp_opt(window.resets_at, 0)
            .single()
            .map(|t| t.format("%m-%d %H:%M").to_string())
            .unwrap_or_default();
        // 窗口已过重置时刻的快照只反映上一轮窗口，如实标注已重置。
        let reset_text = if window.resets_at > now_unix {
            let countdown = usage::reset_countdown_label_lang(
                window.window_minutes,
                window.resets_at - now_unix,
                lang(),
            );
            trf(CliKey::UsageResetsIn, &[&countdown, &exact])
        } else {
            trf(CliKey::UsageWindowReset, &[&exact])
        };
        println!(
            "{}",
            trf(
                CliKey::UsageLine,
                &[
                    &usage::window_display_name_lang(window.window_minutes, lang()),
                    &format!("{:.0}", window.used_percent),
                    &remaining.to_string(),
                    &reset_text,
                ],
            )
        );
    }
}

fn run_hook(agent: &str, event: &str, dump_stdin: bool) {
    let mut raw = String::new();
    let _ = std::io::stdin().read_to_string(&mut raw);

    if dump_stdin {
        let _ = paths::ensure_dirs();
        let file = paths::data_dir().join("logs").join(format!(
            "payload-{}-{}.json",
            agent,
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        ));
        let _ = std::fs::write(file, &raw);
    }

    let mut payload: Value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({}));
    if event == "prompt" {
        if let Some(hint) = mapping::map_prompt(&payload) {
            if !hint.session_id.is_empty() {
                let _ = session::save_hint(&hint.session_id, &hint.title, &hint.cwd);
            }
        }
        // prompt 只记标题线索，不发提醒。
        return;
    }
    // DSH 的审批理由带各语言原文：按界面语言挑一句顶替默认的；旧版插件没带原文时保持原样。
    if agent == "dsh" && event == "permission" {
        integrations::apply_dsh_approval_language(&mut payload, lang());
    }
    let cached = mapping::session_id_of(&payload)
        .as_deref()
        .and_then(session::load_hint);
    if let Some(ev) = mapping::map_event(agent, event, &payload, cached.as_ref()) {
        let _ = deliver(ev);
    }
    // hook 模式下 stdout 必须保持为空，避免被智能体当作结构化输出解析。
}

fn deliver(event: Event) -> Value {
    let rt = runtime();
    match rt.block_on(ipc::send_event(&event)) {
        Ok(v) => v,
        Err(err) => {
            let spooled = spool(&event);
            json!({
                "ok": false,
                "queued": spooled,
                "error": err,
                "agent": event.agent,
                "event": event.event
            })
        }
    }
}

fn spool(event: &Event) -> bool {
    if paths::ensure_dirs().is_err() {
        return false;
    }
    let name = format!(
        "{}-{}.json",
        chrono::Local::now().format("%Y%m%d%H%M%S%.3f"),
        uuid::Uuid::new_v4()
    );
    let path = paths::spool_dir().join(name);
    match serde_json::to_vec(event) {
        Ok(data) => std::fs::write(path, data).is_ok(),
        Err(_) => false,
    }
}

fn zcode_config_path() -> Result<PathBuf, String> {
    paths::zcode_cli_dir()
        .map(|dir| dir.join("config.json"))
        .filter(|p| p.exists())
        .ok_or_else(|| tr(CliKey::ErrZcodeNotFound).to_string())
}

fn managed_hook(exe: &str, agent: &str, event: &str, dump_stdin: bool) -> Value {
    let mut args = vec![
        "hook".to_string(),
        "--agent".to_string(),
        agent.to_string(),
        "--event".to_string(),
        event.to_string(),
    ];
    if dump_stdin {
        args.push("--dump-stdin".into());
    }
    args.push("--managed-by".into());
    args.push("agentbell".into());
    json!({
        "type": "process",
        "command": exe,
        "args": args,
        "timeoutMs": 300,
        "statusMessage": "AgentBell"
    })
}

fn is_managed_entry(entry: &Value) -> bool {
    entry
        .get("hooks")
        .and_then(|h| h.as_array())
        .map(|hooks| {
            hooks.iter().any(|hook| {
                let args = hook.get("args").and_then(|a| a.as_array());
                let has_marker = args
                    .map(|a| a.iter().any(|v| v.as_str() == Some("agentbell")))
                    .unwrap_or(false);
                let status = hook.get("statusMessage").and_then(|s| s.as_str());
                has_marker || status == Some("AgentBell")
            })
        })
        .unwrap_or(false)
}

/// 两个文件内容是否完全一致；任一文件读不到时视为不一致。
/// 只比大小不可靠：改动后大小恰好相同（如嵌入的界面资源变化）会被误判为未变化、漏部署。
fn files_identical(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (std::fs::read(a), std::fs::read(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

fn setup(no_autostart: bool) -> Result<Value, String> {
    let target = paths::install_dir();
    std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;

    let source = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .parent()
        .map(|p| p.to_path_buf())
        .ok_or_else(|| tr(CliKey::ErrLocateExeDir).to_string())?;

    // 先算出哪些文件有变化：全部未变化时不打扰运行中的后台。
    let changed: Vec<&str> = paths::exe_names()
        .into_iter()
        .filter(|name| {
            let from = source.join(name);
            let to = target.join(name);
            from.exists()
                && !files_identical(&from, &to)
        })
        .collect();

    // 覆盖前先让旧实例正常退出，避免托盘残留与文件占用
    let target_exe = target.join(paths::daemon_exe_name());
    if !changed.is_empty() && target_exe.exists() {
        ask_daemon_to_quit_and_wait(&target_exe);
    }

    let mut copied = Vec::new();
    let mut skipped = Vec::new();
    for name in paths::exe_names() {
        let from = source.join(name);
        if !from.exists() {
            continue;
        }
        let to = target.join(name);
        // 内容一致视为未变化，跳过复制：避免目标文件被运行中的会话占用时部署失败。
        // 按内容而不是按大小比对——大小恰好相同、内容不同时会误判为未变化、漏部署。
        if files_identical(&from, &to) {
            skipped.push(name);
            continue;
        }
        if std::fs::copy(&from, &to).is_err() {
            // 目标被运行中的进程占用时（如 ZCode 会话正挂着 MCP 服务），
            // 先把旧文件改名让位再放新文件；改名也失败才报错。
            let old = target.join(format!("{name}.old"));
            let _ = std::fs::remove_file(&old);
            std::fs::rename(&to, &old).map_err(|e| trf(CliKey::ErrCopyFailed, &[name, &e.to_string()]))?;
            std::fs::copy(&from, &to)
                .map_err(|e| trf(CliKey::ErrReplaceFailedOldKept, &[name, &e.to_string()]))?;
        }
        copied.push(name);
    }
    if copied.is_empty() && skipped.is_empty() {
        return Err(tr(CliKey::ErrNoInstallableExe).into());
    }

    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut autostart = false;
    #[cfg(windows)]
    if !no_autostart {
        let exe = target.join(paths::daemon_exe_name());
        if exe.exists() {
            let exe_str = exe.to_string_lossy().to_string();
            let output = std::process::Command::new("reg")
                .args([
                    "add",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                    "/v",
                    "AgentBell",
                    "/t",
                    "REG_SZ",
                    "/d",
                    exe_str.as_str(),
                    "/f",
                ])
                .output()
                .map_err(|e| e.to_string())?;
            autostart = output.status.success();
            if !autostart {
                return Err(trf(
                    CliKey::ErrAutostartWriteFailed,
                    &[&String::from_utf8_lossy(&output.stderr)],
                ));
            }
        }
    }
    #[cfg(not(windows))]
    {
        // macOS（launchd）/Linux（桌面自启动文件）的开机自启见 docs/zh-CN/cross-platform.md，
        // 当前版本需要用户自行把 agentbell 加入登录项。
        let _ = no_autostart;
    }

    Ok(json!({
        "ok": true,
        "install_dir": target.to_string_lossy(),
        "copied": copied,
        "skipped_unchanged": skipped,
        "autostart": autostart,
        "hint": if cfg!(windows) {
            tr(CliKey::HintStartWindows)
        } else {
            tr(CliKey::HintStartUnix)
        }
    }))
}

fn install(agent: &str, dry_run: bool, dump_stdin: bool) -> Result<Value, String> {
    match agent {
        "zcode" => install_zcode(dry_run, dump_stdin),
        "claudecode" => integrations::install_claudecode(dry_run),
        "qodercn" | "qoder" => integrations::install_qoder(dry_run),
        "workbuddy" => integrations::install_workbuddy(dry_run),
        "codex" => integrations::install_codex(dry_run),
        "trae" | "trae-cn" => integrations::install_trae(dry_run),
        "dsh" => integrations::install_dsh(dry_run, None),
        other => Err(trf(CliKey::ErrAgentUnsupported, &[other])),
    }
}

/// mcp.exe 的安装来源：优先正式安装目录，其次与当前程序同目录。
fn mcp_source() -> Result<PathBuf, String> {
    let exe_name = paths::mcp_exe_name();
    let installed = paths::install_dir().join(exe_name);
    if installed.exists() {
        return Ok(installed);
    }
    let sibling = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .parent()
        .map(|p| p.join(exe_name))
        .ok_or_else(|| trf(CliKey::ErrLocateExe, &[exe_name]))?;
    if sibling.exists() {
        Ok(sibling)
    } else {
        Err(trf(CliKey::ErrExeNotFoundTried, &[exe_name, &sibling.display().to_string()]))
    }
}

fn install_zcode(dry_run: bool, dump_stdin: bool) -> Result<Value, String> {
    let config_path = zcode_config_path()?;
    let raw = std::fs::read_to_string(&config_path).map_err(|e| e.to_string())?;
    let mut cfg: Value = serde_json::from_str(&raw).map_err(|e| trf(CliKey::ErrConfigInvalidJson, &[&e.to_string()]))?;
    let exe = paths::cli_source()
        .map_err(|e| e.to_string())?
        .to_string_lossy()
        .to_string();

    let root = cfg
        .as_object_mut()
        .ok_or_else(|| tr(CliKey::ErrConfigTopNotObject).to_string())?;

    let mut changes: Vec<String> = Vec::new();

    let hooks = root.entry("hooks").or_insert_with(|| json!({}));
    let hooks_obj = hooks
        .as_object_mut()
        .ok_or_else(|| tr(CliKey::ErrHooksNotObject).to_string())?;
    if !hooks_obj
        .get("enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        hooks_obj.insert("enabled".into(), json!(true));
        changes.push(tr(CliKey::ChangeHooksEnabled).into());
    }
    hooks_obj
        .entry("timeoutMs")
        .or_insert_with(|| json!(5000));

    // 链式转发检测（1.3 第 12 条）：用户已有的通知 hook 原样保留，
    // AgentBell 条目追加在其后，不覆盖。在改动之前先数一遍。
    let user_hooks = hooks_obj
        .get("events")
        .map(|events| {
            integrations::count_user_hook_entries(
                events,
                &["UserPromptSubmit", "Stop", "PermissionRequest", "PostToolUseFailure"],
                is_managed_entry,
            )
        })
        .unwrap_or(0);
    if user_hooks > 0 {
        changes.push(trf(
            CliKey::ChangeUserHooksKept,
            &[&user_hooks.to_string()],
        ));
    }

    let events = hooks_obj.entry("events").or_insert_with(|| json!({}));
    let events_obj = events
        .as_object_mut()
        .ok_or_else(|| tr(CliKey::ErrHooksEventsNotObject).to_string())?;

    for (native, mapped) in [
        ("UserPromptSubmit", "prompt"),
        ("Stop", "stop"),
        ("PermissionRequest", "permission"),
        ("PostToolUseFailure", "error"),
    ] {
        let arr = events_obj
            .entry(native)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| trf(CliKey::ErrHooksEventNotArray, &[native]))?;
        let before = arr.len();
        arr.retain(|entry| !is_managed_entry(entry));
        arr.push(json!({ "hooks": [managed_hook(&exe, "zcode", mapped, dump_stdin)] }));
        if arr.len() != before {
            changes.push(trf(CliKey::ChangeEventUpdated, &[native]));
        }
    }

    // MCP：登记 agentbell 接口服务，让智能体能主动发提醒。
    let has_mcp = mcp_source().ok();
    if let Some(mcp_exe) = has_mcp.clone() {
        let mcp = root
            .entry("mcp".to_string())
            .or_insert_with(|| json!({ "servers": {} }));
        let servers = mcp
            .as_object_mut()
            .ok_or_else(|| tr(CliKey::ErrMcpNotObject).to_string())?
            .entry("servers".to_string())
            .or_insert_with(|| json!({}));
        let servers_obj = servers
            .as_object_mut()
            .ok_or_else(|| tr(CliKey::ErrMcpServersNotObject).to_string())?;
        let existing = servers_obj.get("agentbell");
        let target = json!({
            "type": "stdio",
            "command": mcp_exe.to_string_lossy(),
            "args": [],
            "timeoutMs": 30000
        });
        if existing != Some(&target) {
            servers_obj.insert("agentbell".into(), target);
            changes.push(tr(CliKey::ChangeMcpRegistered).into());
        }
    }

    let rendered = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
    if dry_run {
        return Ok(json!({
            "ok": true,
            "dry_run": true,
            "agent": "zcode",
            "path": config_path.to_string_lossy(),
            "changes": changes,
            "hooks": cfg.get("hooks").cloned().unwrap_or(Value::Null),
        }));
    }

    let mut backed_up: Option<PathBuf> = None;
    let mut skill_installed = false;
    if rendered != raw {
        // 接入安全网（1.3 第 12 条）：改动前先把原配置备份进 AgentBell 数据目录，
        // 同一文件重复安装只覆盖保留最近一次；卸载时用它一键还原。
        backed_up = integrations::backup_to_data_dir("zcode", &config_path)?;

        let tmp = config_path.with_extension("json.agentbell-tmp");
        std::fs::write(&tmp, rendered.as_bytes()).map_err(|e| trf(CliKey::ErrWriteFailed, &[&e.to_string()]))?;
        std::fs::rename(&tmp, &config_path).map_err(|e| trf(CliKey::ErrReplaceFailed, &[&e.to_string()]))?;
    }

    // 技能包：~/.zcode/skills 自动发现，无需登记。
    if let Some(skill_dir) = paths::zcode_skill_dir() {
        let target = skill_dir.join("agentbell-notify").join("SKILL.md");
        std::fs::create_dir_all(target.parent().unwrap_or(&skill_dir))
            .map_err(|e| trf(CliKey::ErrCreateSkillDirFailed, &[&e.to_string()]))?;
        std::fs::write(&target, skill_markdown())
            .map_err(|e| trf(CliKey::ErrWriteSkillFailed, &[&e.to_string()]))?;
        skill_installed = true;
        changes.push(trf(CliKey::ChangeSkillWritten, &["agentbell-notify", "~/.zcode/skills"]).into());
    }

    let mut out = json!({
        "ok": true,
        "agent": "zcode",
        "path": config_path.to_string_lossy(),
        "changes": changes,
        "action": tr(CliKey::ActionNewZcodeSessionHooks)
    });
    if let Some(backup) = backed_up {
        out["backups"] = json!([backup.to_string_lossy()]);
    }
    if dump_stdin {
        out["dump_stdin"] = json!(true);
        out["dump_hint"] = json!(tr(CliKey::DumpHintZcode));
    }
    if let Some(mcp_exe) = has_mcp {
        out["mcp"] = json!(mcp_exe.to_string_lossy());
    }
    if skill_installed {
        out["skill"] = json!("agentbell-notify");
    }
    Ok(out)
}

fn uninstall(agent: &str, dry_run: bool) -> Result<Value, String> {
    match agent {
        "zcode" => {
            if dry_run {
                return Err(tr(CliKey::ErrZcodeUninstallNoDryRun).into());
            }
            uninstall_zcode(agent)
        }
        "claudecode" => integrations::uninstall_claudecode(dry_run),
        "qodercn" | "qoder" => integrations::uninstall_qoder(dry_run),
        "workbuddy" => integrations::uninstall_workbuddy(dry_run),
        "codex" => integrations::uninstall_codex(dry_run),
        "trae" | "trae-cn" => integrations::uninstall_trae(dry_run),
        "dsh" => integrations::uninstall_dsh(dry_run, None),
        other => Err(trf(CliKey::ErrAgentUnsupported, &[other])),
    }
}

fn uninstall_zcode(agent: &str) -> Result<Value, String> {
    if agent != "zcode" {
        return Err(trf(CliKey::ErrAgentUnsupported, &[agent]));
    }
    let config_path = zcode_config_path()?;

    // 接入安全网（1.3 第 12 条）：优先一键还原最近一次安装前备份（有备份才恢复）；
    // 没有备份或还原中断时，退回下面的精确移除。卸载不生成新备份，
    // 否则会覆盖安装前那份，下次还原就错位了。
    let mut restored: Vec<PathBuf> = Vec::new();
    let mut restore_note = String::new();
    match integrations::restore_from_backup("zcode", false) {
        Ok(report) => {
            restored = report.restored.into_iter().map(|(p, _)| p).collect();
            for original in &report.skipped {
                restore_note
                    .push_str(&trf(CliKey::NoteBackupExpired, &[&original.display().to_string()]));
            }
        }
        Err(e) => {
            restore_note = trf(CliKey::NoteRestoreInterrupted, &[&e]);
        }
    }
    let config_reverted = !restored.is_empty();

    let mut removed = 0usize;
    let mut mcp_removed = false;
    if !config_reverted {
        // 无备份可还原：精确移除 hooks 与 MCP 里 AgentBell 自己登记的条目。
        let raw = std::fs::read_to_string(&config_path).map_err(|e| e.to_string())?;
        let mut cfg: Value =
            serde_json::from_str(&raw).map_err(|e| trf(CliKey::ErrConfigInvalidJson, &[&e.to_string()]))?;

        if let Some(events) = cfg
            .get_mut("hooks")
            .and_then(|h| h.get_mut("events"))
            .and_then(|e| e.as_object_mut())
        {
            for (_, value) in events.iter_mut() {
                if let Some(arr) = value.as_array_mut() {
                    let before = arr.len();
                    arr.retain(|entry| !is_managed_entry(entry));
                    removed += before - arr.len();
                }
            }
        }

        // MCP：只移除指向 agentbell-mcp 的登记，不动用户其他服务。
        if let Some(servers) = cfg
            .get_mut("mcp")
            .and_then(|m| m.get_mut("servers"))
            .and_then(|s| s.as_object_mut())
        {
            let is_ours = servers
                .get("agentbell")
                .and_then(|s| s.get("command"))
                .and_then(|c| c.as_str())
                .map(|c| c.contains("agentbell-mcp"))
                .unwrap_or(false);
            if is_ours && servers.remove("agentbell").is_some() {
                mcp_removed = true;
            }
        }

        if removed > 0 || mcp_removed {
            let rendered = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
            let tmp = config_path.with_extension("json.agentbell-tmp");
            std::fs::write(&tmp, rendered.as_bytes()).map_err(|e| trf(CliKey::ErrWriteFailed, &[&e.to_string()]))?;
            std::fs::rename(&tmp, &config_path).map_err(|e| trf(CliKey::ErrReplaceFailed, &[&e.to_string()]))?;
        }
    }

    let mut skill_removed = false;
    if let Some(skill_dir) = paths::zcode_skill_dir() {
        let target = skill_dir.join("agentbell-notify");
        if target.exists() {
            let _ = std::fs::remove_dir_all(&target);
            skill_removed = true;
        }
    }

    if !config_reverted && removed == 0 && !mcp_removed && !skill_removed && restore_note.is_empty()
    {
        return Ok(json!({"ok": true, "agent": "zcode", "removed": 0, "note": tr(CliKey::NoteNoManagedEntries)}));
    }

    let mut out = json!({
        "ok": true,
        "agent": "zcode",
        "path": config_path.to_string_lossy(),
        "removed": removed,
        "mcp_removed": mcp_removed,
        "skill_removed": skill_removed,
        "action": tr(CliKey::ActionNewZcodeSessionApply)
    });
    if config_reverted {
        out["restored"] = json!(
            restored
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect::<Vec<_>>()
        );
        out["note"] = json!(tr(CliKey::NoteRestoredFromBackup));
    }
    if !restore_note.is_empty() {
        out["restore_note"] = json!(restore_note);
    }
    Ok(out)
}

/* ---------------- uninstall-app：卸载整个软件 ---------------- */

/// 卸载动作（结构化）：纯函数只产出这个清单，执行层按类型落实、输出层按类型取词条。
#[derive(Debug, Clone, PartialEq, Eq)]
enum UninstallAppAction {
    /// 删除开机自启登记（仅当登记指向本次要删的安装目录里的后台程序）。
    RemoveAutostart,
    /// 让后台退出，并等它的 exe 可写。
    StopDaemon,
    /// 结束对话接入小进程：它可能一直占着安装目录里的文件。
    StopBridges,
    /// 本程序自己也在安装目录里：先改名让位，退出后由延迟命令收尾。
    RenameSelf { to_name: String },
    /// 删除安装目录；leftover 是需要延迟命令删除的本程序改名文件（不在安装目录运行时为 None）。
    DeleteInstallDir { leftover: Option<String> },
    /// 删除数据目录（--purge-data 且没有被备份拒绝时才有）。
    DeleteDataDir,
}

/// 自启登记的三种状态：要删、指向别处保留、本来就没登记。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AutostartState {
    Remove,
    Kept,
    Absent,
}

/// 算计划用的输入：所有事实由调用方从磁盘/注册表读好传入，纯函数只算不碰。
#[derive(Debug, Clone)]
struct UninstallAppInput {
    install_dir: PathBuf,
    current_exe: Option<PathBuf>,
    /// 注册表 Run 键里 AgentBell 的值；没登记为 None。
    autostart_value: Option<String>,
    yes: bool,
    purge_data: bool,
    /// 数据目录 backups/ 里是否还有接入备份。
    has_backups: bool,
}

/// 纯函数算出的决定。
#[derive(Debug, Clone, PartialEq, Eq)]
struct UninstallAppDecision {
    /// 带 --yes 时要执行的动作清单；不带时为空（只输出计划）。
    actions: Vec<UninstallAppAction>,
    autostart: AutostartState,
    /// purge 因还有备份被拒绝。
    purge_refused: bool,
    /// 本程序在安装目录里、需要自我改名（与 actions 是否为空无关，供展示计划用）。
    renames_self: bool,
}

/// 路径文本归一化：全小写、正反斜杠统一，供 Windows 上大小写不敏感的比较。
fn norm_path_text(path: &Path) -> String {
    path.to_string_lossy().to_lowercase().replace('/', "\\")
}

/// child 是否位于 parent 目录里（大小写不敏感）。
fn is_inside_dir(child: &Path, parent: &Path) -> bool {
    norm_path_text(child).starts_with(&format!("{}\\", norm_path_text(parent)))
}

/// 自启登记的值是否指向本次要删的安装目录里的后台程序。
/// 大小写不敏感、容忍首尾引号；空值与没登记都算不指向。
fn autostart_points_here(value: Option<&str>, install_dir: &Path, daemon_exe: &str) -> bool {
    let Some(value) = value else {
        return false;
    };
    let cleaned = value.trim().trim_matches('"').trim();
    if cleaned.is_empty() {
        return false;
    }
    let registered = Path::new(cleaned);
    let (Some(dir), Some(name)) = (registered.parent(), registered.file_name()) else {
        return false;
    };
    norm_path_text(dir) == norm_path_text(install_dir)
        && name.to_string_lossy().to_lowercase() == daemon_exe.to_lowercase()
}

/// 算卸载计划：只依据传入的事实决定做哪些动作，不读盘、不碰注册表。
/// 没带 --yes 时动作清单为空（只展示计划）；有备份时拒绝 purge。
fn plan_uninstall_app(input: &UninstallAppInput) -> UninstallAppDecision {
    let daemon = paths::daemon_exe_name();
    let autostart = if autostart_points_here(
        input.autostart_value.as_deref(),
        &input.install_dir,
        daemon,
    ) {
        AutostartState::Remove
    } else {
        match input.autostart_value.as_deref() {
            None => AutostartState::Absent,
            Some(value) if value.trim().trim_matches('"').trim().is_empty() => {
                AutostartState::Absent
            }
            Some(_) => AutostartState::Kept,
        }
    };
    let self_in_install_dir = input
        .current_exe
        .as_deref()
        .map(|exe| is_inside_dir(exe, &input.install_dir))
        .unwrap_or(false);
    let purge_refused = input.purge_data && input.has_backups;

    let mut actions: Vec<UninstallAppAction> = Vec::new();
    if autostart == AutostartState::Remove {
        actions.push(UninstallAppAction::RemoveAutostart);
    }
    actions.push(UninstallAppAction::StopDaemon);
    actions.push(UninstallAppAction::StopBridges);
    if self_in_install_dir {
        let to_name = format!("{}.old", paths::cli_exe_name());
        actions.push(UninstallAppAction::RenameSelf {
            to_name: to_name.clone(),
        });
        actions.push(UninstallAppAction::DeleteInstallDir {
            leftover: Some(to_name),
        });
    } else {
        actions.push(UninstallAppAction::DeleteInstallDir { leftover: None });
    }
    if input.purge_data && !purge_refused {
        actions.push(UninstallAppAction::DeleteDataDir);
    }

    UninstallAppDecision {
        actions: if input.yes { actions } else { Vec::new() },
        autostart,
        purge_refused,
        renames_self: self_in_install_dir,
    }
}

/// 把决定翻成给人看的计划（每条一句话）。
// 非 Windows 平台在动手前就返回「仅支持 Windows」，走不到这里。
#[cfg_attr(not(windows), allow(dead_code))]
fn uninstall_app_plan_lines(
    decision: &UninstallAppDecision,
    input: &UninstallAppInput,
) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    match decision.autostart {
        AutostartState::Remove => lines.push(tr(CliKey::UaAutostartRemoved).to_string()),
        AutostartState::Kept => lines.push(trf(
            CliKey::UaAutostartKept,
            &[input.autostart_value.as_deref().unwrap_or_default()],
        )),
        AutostartState::Absent => lines.push(tr(CliKey::UaAutostartAbsent).to_string()),
    }
    lines.push(tr(CliKey::UaStopDaemon).to_string());
    lines.push(tr(CliKey::UaStopBridges).to_string());
    if decision.renames_self {
        let to_name = format!("{}.old", paths::cli_exe_name());
        lines.push(trf(CliKey::UaRenameSelf, &[&to_name]));
    }
    lines.push(trf(
        CliKey::UaDeleteInstallDir,
        &[&input.install_dir.to_string_lossy()],
    ));
    if input.purge_data && !decision.purge_refused {
        lines.push(trf(CliKey::UaDeleteDataDir, &[&paths::data_dir().to_string_lossy()]));
    }
    if decision.purge_refused {
        lines.push(tr(CliKey::UaPurgeRefused).to_string());
    }
    if !input.yes {
        lines.push(tr(CliKey::UaNeedYes).to_string());
    }
    lines
}

/// 从 reg query 的输出里解析 AgentBell 的值。
/// 行形如：AgentBell    REG_SZ    C:\...\agentbell.exe（值可能含空格，取类型名之后的部分）。
/// 值名必须整词相等，避免误读 AgentBellBackup 之类的相邻登记；没有该值返回 None。
#[cfg(windows)]
fn parse_autostart_value(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        let mut parts = line.splitn(2, char::is_whitespace);
        if parts.next() != Some("AgentBell") {
            continue;
        }
        let rest = parts.next().unwrap_or("");
        if let Some(type_at) = rest.find("REG_SZ") {
            return Some(rest[type_at + "REG_SZ".len()..].trim().to_string());
        }
    }
    None
}

/// Windows 注册表 Run 键里 AgentBell 的当前值；读不到（reg 失败、没有该值）返回 None。
#[cfg(windows)]
fn read_autostart_value() -> Option<String> {
    let output = std::process::Command::new("reg")
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
            "/v",
            "AgentBell",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_autostart_value(&String::from_utf8_lossy(&output.stdout))
}

/// 数据目录 backups/ 里是否还有各助手的接入备份（目录里有任何条目就算有）。
// 非 Windows 平台在动手前就返回「仅支持 Windows」，走不到这里。
#[cfg_attr(not(windows), allow(dead_code))]
fn data_dir_has_backups() -> bool {
    std::fs::read_dir(paths::backups_dir())
        .map(|entries| entries.filter_map(|e| e.ok()).next().is_some())
        .unwrap_or(false)
}

/// 让运行中的后台退出，并等它的 exe 可写。setup 覆盖文件、uninstall-app 删目录共用。
fn ask_daemon_to_quit_and_wait(target_exe: &Path) {
    let _ = runtime().block_on(ipc::send_command("quit", json!({})));
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(150));
        if std::fs::OpenOptions::new()
            .append(true)
            .open(target_exe)
            .is_ok()
        {
            break;
        }
    }
}

/// Windows 进程创建标志：不显示子进程窗口（不让 cmd.exe / taskkill 闪出黑框）。
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 收尾命令文本（纯函数）：等 3 秒后删掉本程序改名让出的文件，再把安装目录移除。
/// rmdir 不带 /s：目录里若还有删不掉的残留（已当场如实报告），不强删，留给用户手动处理。
/// 用 ping 计时等 3 秒：timeout 在无交互控制台的子进程里会立即退出，等不够。
fn late_cleanup_script(leftover: &Path, install_dir: &Path) -> String {
    format!(
        "ping -n 4 127.0.0.1 >nul & del /f /q \"{leftover}\" & rmdir /q \"{dir}\"",
        leftover = leftover.display(),
        dir = install_dir.display(),
    )
}

/// 当场要删的目录条目（纯函数）：除收尾文件 leftover_name 以外的全部
/// （包括更新时让位的 *.old 旧文件；Windows 文件名大小写不敏感）。
fn entries_to_delete_now(entry_names: &[String], leftover_name: &str) -> Vec<String> {
    let leftover_lower = leftover_name.to_lowercase();
    entry_names
        .iter()
        .filter(|entry| entry.to_lowercase() != leftover_lower)
        .cloned()
        .collect()
}

/// Windows 下不显示窗口地拉起收尾命令：等几秒后删掉本程序改名让出的文件，
/// 再移除已清空的安装目录。当前进程退出不影响它继续执行。
#[cfg(windows)]
fn spawn_late_cleanup(leftover: &Path, install_dir: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let script = late_cleanup_script(leftover, install_dir);
    // 用 raw_arg 原样传整段脚本：普通传参会给脚本整体再加一层引号、并把里面的引号
    // 转义成 \"，cmd.exe 不认这种转义，会报「文件名、目录名或卷标语法不正确」。
    std::process::Command::new("cmd")
        .raw_arg("/C")
        .raw_arg(&script)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|e| trf(CliKey::ErrStartProgramFailed, &["cmd.exe", &e.to_string()]))
}

/// 强制结束指定映像名的进程（taskkill /F /IM），不显示窗口；失败原样返回，
/// 由调用方决定要不要当作错误（进程本来就没在运行时报找不到，属正常）。
#[cfg(windows)]
fn kill_process_by_image(image_name: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let output = std::process::Command::new("taskkill")
        .args(["/F", "/IM", image_name])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

/// 卸载整个软件。不带 --yes（或 --dry-run）只输出计划；带了才真正动手删。
fn run_uninstall_app(dry_run: bool, yes: bool, purge_data: bool) -> Result<Value, String> {
    if !cfg!(windows) {
        // 仅支持 Windows：其他平台还没有跨平台的安装与自启登记方案。
        return Err(tr(CliKey::ErrUninstallAppWindowsOnly).into());
    }
    run_uninstall_app_windows(dry_run, yes, purge_data)
}

/// 非 Windows 不会走到这里（run_uninstall_app 已先行拒绝）。
#[cfg(not(windows))]
fn run_uninstall_app_windows(dry_run: bool, yes: bool, purge_data: bool) -> Result<Value, String> {
    let _ = (dry_run, yes, purge_data);
    unreachable!("run_uninstall_app refuses on non-Windows before calling this")
}

#[cfg(windows)]
fn run_uninstall_app_windows(dry_run: bool, yes: bool, purge_data: bool) -> Result<Value, String> {
    let install_dir = paths::install_dir();
    let data_dir = paths::data_dir();
    let input = UninstallAppInput {
        current_exe: std::env::current_exe().ok(),
        autostart_value: read_autostart_value(),
        has_backups: data_dir_has_backups(),
        install_dir: install_dir.clone(),
        yes,
        purge_data,
    };
    let decision = plan_uninstall_app(&input);
    let plan = uninstall_app_plan_lines(&decision, &input);

    if dry_run || !yes {
        let mut out = json!({
            "ok": true,
            "executed": false,
            "install_dir": install_dir.to_string_lossy(),
            "data_dir": data_dir.to_string_lossy(),
            "plan": plan,
            "autostart": match decision.autostart {
                AutostartState::Remove => "remove",
                AutostartState::Kept => "kept",
                AutostartState::Absent => "absent",
            },
            "purge_refused": decision.purge_refused,
            "purge_data": purge_data,
        });
        if dry_run {
            out["dry_run"] = json!(true);
        }
        return Ok(out);
    }

    let mut executed: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut residual: Option<Vec<String>> = None;
    for action in decision.actions.clone() {
        match action {
            UninstallAppAction::RemoveAutostart => {
                let output = std::process::Command::new("reg")
                    .args([
                        "delete",
                        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                        "/v",
                        "AgentBell",
                        "/f",
                    ])
                    .output()
                    .map_err(|e| e.to_string())?;
                if !output.status.success() {
                    return Err(trf(
                        CliKey::ErrAutostartDeleteFailed,
                        &[&String::from_utf8_lossy(&output.stderr)],
                    ));
                }
                executed.push(tr(CliKey::UaAutostartRemoved).to_string());
            }
            UninstallAppAction::StopDaemon => {
                let target_exe = install_dir.join(paths::daemon_exe_name());
                if target_exe.exists() {
                    ask_daemon_to_quit_and_wait(&target_exe);
                }
                executed.push(tr(CliKey::UaStopDaemon).to_string());
            }
            UninstallAppAction::StopBridges => {
                // 对话接入小进程由各 AI 助手拉起，会一直占着安装目录里的文件：
                // 装了它才结束；没在运行时 taskkill 会报找不到，属正常，不当作错误。
                if install_dir.join(paths::mcp_exe_name()).exists() {
                    let _ = kill_process_by_image(paths::mcp_exe_name());
                }
                executed.push(tr(CliKey::UaStopBridges).to_string());
            }
            UninstallAppAction::RenameSelf { to_name } => {
                let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                std::fs::rename(&exe, install_dir.join(&to_name))
                    .map_err(|e| trf(CliKey::ErrRenameSelfFailed, &[&e.to_string()]))?;
                executed.push(trf(CliKey::UaRenameSelf, &[&to_name]));
            }
            UninstallAppAction::DeleteInstallDir { leftover } => {
                if !install_dir.exists() {
                    notes.push(tr(CliKey::UaInstallDirMissing).to_string());
                } else if let Some(name) = leftover {
                    // 本程序占着自己的 exe 删不掉：先当场删掉目录里其他全部条目，
                    // 删不掉的如实报告；改名让位出的本文件由脱离当前进程的
                    // cmd.exe 等几秒收尾（rmdir 不带 /s，残留不会被强删）。
                    let entry_names: Vec<String> = std::fs::read_dir(&install_dir)
                        .map(|entries| {
                            entries
                                .filter_map(|e| e.ok())
                                .filter_map(|e| e.file_name().to_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    let mut residual_now: Vec<String> = Vec::new();
                    for entry in entries_to_delete_now(&entry_names, &name) {
                        let path = install_dir.join(&entry);
                        let deleted = if path.is_dir() {
                            std::fs::remove_dir_all(&path)
                        } else {
                            std::fs::remove_file(&path)
                        };
                        if deleted.is_err() {
                            residual_now.push(path.to_string_lossy().to_string());
                        }
                    }
                    if !residual_now.is_empty() {
                        notes.push(trf(
                            CliKey::UaDeletePartial,
                            &[&residual_now.join(tr(CliKey::SepItems))],
                        ));
                        residual = Some(residual_now);
                    }
                    let old = install_dir.join(&name);
                    spawn_late_cleanup(&old, &install_dir)?;
                } else {
                    let _ = std::fs::remove_dir_all(&install_dir);
                    if install_dir.exists() {
                        let remaining: Vec<String> = std::fs::read_dir(&install_dir)
                            .map(|entries| {
                                entries
                                    .filter_map(|e| e.ok())
                                    .map(|e| e.path().to_string_lossy().to_string())
                                    .collect()
                            })
                            .unwrap_or_default();
                        if !remaining.is_empty() {
                            notes.push(trf(CliKey::UaDeletePartial, &[&remaining.join(tr(CliKey::SepItems))]));
                            residual = Some(remaining);
                        }
                    }
                }
                executed.push(trf(
                    CliKey::UaDeleteInstallDir,
                    &[&install_dir.to_string_lossy()],
                ));
            }
            UninstallAppAction::DeleteDataDir => {
                // 动手前再核一遍备份（算计划到执行之间间隔虽短，删数据目录必须稳）。
                if data_dir_has_backups() {
                    notes.push(tr(CliKey::UaPurgeRefused).to_string());
                } else {
                    std::fs::remove_dir_all(&data_dir).map_err(|e| {
                        trf(CliKey::ErrDeleteDirFailed, &[
                            &data_dir.to_string_lossy(),
                            &e.to_string(),
                        ])
                    })?;
                    executed.push(trf(CliKey::UaDeleteDataDir, &[&data_dir.to_string_lossy()]));
                }
            }
        }
    }

    let mut out = json!({
        "ok": true,
        "executed": true,
        "install_dir": install_dir.to_string_lossy(),
        "data_dir": data_dir.to_string_lossy(),
        "plan": plan,
        "actions": executed,
        "autostart": match decision.autostart {
            AutostartState::Remove => "remove",
            AutostartState::Kept => "kept",
            AutostartState::Absent => "absent",
        },
        "purge_refused": decision.purge_refused,
        "purge_data": purge_data,
    });
    if !notes.is_empty() {
        out["notes"] = json!(notes);
    }
    if let Some(remaining) = residual {
        out["residual"] = json!(remaining);
    }
    Ok(out)
}

/// WorkBuddy 接入的多维自检：注册表、启用状态、市场、hooks、CLI、MCP、Skill。
/// 只读取本机配置，不写入任何文件。
fn workbuddy_health(home: &Path) -> Value {
    let base = home.join(".workbuddy");
    let plugins = base.join("plugins");
    let plugin_root = plugins
        .join("marketplaces")
        .join("agentbell-local")
        .join("plugins")
        .join("agentbell");
    let mut checks: Vec<(&str, bool, String)> = Vec::new();

    let registry = plugins.join("installed_plugins.json");
    let registered = std::fs::read_to_string(&registry)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .map(|v| {
            v.get("plugins")
                .and_then(|p| p.get("agentbell@agentbell-local"))
                .is_some()
        })
        .unwrap_or(false);
    checks.push((tr(CliKey::WbItemPluginRegistered), registered, registry.to_string_lossy().to_string()));

    let settings = base.join("settings.json");
    let enabled = std::fs::read_to_string(&settings)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .map(|v| {
            v.get("enabledPlugins")
                .and_then(|p| p.get("agentbell@agentbell-local"))
                .and_then(|e| e.as_bool())
                == Some(true)
        })
        .unwrap_or(false);
    checks.push((tr(CliKey::WbItemPluginEnabled), enabled, "enabledPlugins".into()));

    let known = plugins.join("known_marketplaces.json");
    let market_ok = std::fs::read_to_string(&known)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .map(|v| v.get("agentbell-local").is_some())
        .unwrap_or(false);
    checks.push((tr(CliKey::WbItemLocalMarket), market_ok, "agentbell-local".into()));

    let hooks_path = plugin_root.join("hooks").join("hooks.json");
    let hook_count = std::fs::read_to_string(&hooks_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v.get("hooks").and_then(|h| h.as_object()).map(|o| o.len()))
        .unwrap_or(0);
    checks.push((tr(CliKey::WbItemHookEvents), hook_count >= 6, trf(CliKey::WbHookEventsDetail, &[&hook_count.to_string()])));

    let cli = plugin_root.join(paths::cli_exe_name());
    let cli_ok = cli.exists();
    checks.push(("Hook CLI", cli_ok, cli.to_string_lossy().to_string()));

    let mcp_config = base.join("mcp.json");
    let mcp_ok = std::fs::read_to_string(&mcp_config)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| {
            v.get("mcpServers")
                .and_then(|s| s.get("agentbell"))
                .and_then(|e| e.get("command"))
                .and_then(|c| c.as_str())
                .map(|c| Path::new(c).exists())
        })
        .unwrap_or(false);
    checks.push((tr(CliKey::WbItemMcpService), mcp_ok, mcp_config.to_string_lossy().to_string()));

    let skill = base
        .join("skills")
        .join("agentbell-notify")
        .join("SKILL.md");
    let skill_ok = skill.exists();
    checks.push((tr(CliKey::WbItemSkill), skill_ok, skill.to_string_lossy().to_string()));

    let total = checks.len();
    let passed = checks.iter().filter(|(_, ok, _)| *ok).count();
    let missing: Vec<String> = checks
        .iter()
        .filter(|(_, ok, _)| !*ok)
        .map(|(name, _, detail)| trf(CliKey::WbCheckWithDetail, &[name, detail]))
        .collect();
    let detail = if missing.is_empty() {
        trf(
            CliKey::WbAllPassed,
            &[&passed.to_string(), &total.to_string(), &hook_count.to_string()],
        )
    } else {
        trf(
            CliKey::WbSomeFailed,
            &[&passed.to_string(), &total.to_string(), &missing.join(tr(CliKey::SepItems))],
        )
    };
    json!({
        "item": trf(CliKey::ItemAgentIntegration, &["WorkBuddy"]),
        "status": if missing.is_empty() { "pass" } else { "warn" },
        "detail": detail,
        "checks": checks
            .iter()
            .map(|(name, ok, d)| json!({"item": name, "ok": ok, "detail": d}))
            .collect::<Vec<_>>(),
        "fix": if missing.is_empty() { String::new() } else { trf(CliKey::FixRunInstall, &["workbuddy"]) },
    })
}

fn doctor() -> Value {
    let mut items = Vec::new();

    let status = runtime().block_on(ipc::send_command("status", json!({})));
    items.push(match &status {
        Ok(v) => json!({"item": tr(CliKey::ItemDaemonProcess), "status": "pass", "detail": v}),
        // 结论给一句通顺的话（后台没在运行、怎么办）；原始报错只作补充信息，不当结论。
        Err(e) => json!({
            "item": tr(CliKey::ItemDaemonProcess),
            "status": "fail",
            "detail": trf(CliKey::DaemonDownDetail, &[paths::daemon_exe_name()]),
            "error": e,
            "fix": trf(CliKey::FixStartDaemon, &[paths::daemon_exe_name()]),
        }),
    });

    let config = zcode_config_path();
    items.push(match config {
        Ok(path) => {
            let raw = std::fs::read_to_string(&path).unwrap_or_default();
            let cfg: Value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({}));
            let events = cfg
                .get("hooks")
                .and_then(|h| h.get("events"))
                .and_then(|e| e.as_object());
            let count = events
                .map(|events| {
                    events
                        .values()
                        .filter_map(|v| v.as_array())
                        .map(|arr| arr.iter().filter(|e| is_managed_entry(e)).count())
                        .sum::<usize>()
                })
                .unwrap_or(0);
            let enabled = cfg
                .get("hooks")
                .and_then(|h| h.get("enabled"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            // 托管条目引用的 exe 是否仍然存在（防止指向被清理的编译目录）。
            let missing_exe = events
                .map(|events| {
                    events
                        .values()
                        .filter_map(|v| v.as_array())
                        .flat_map(|arr| arr.iter())
                        .filter(|e| is_managed_entry(e))
                        .filter_map(|e| e.get("hooks").and_then(|h| h.as_array()))
                        .flatten()
                        .filter_map(|h| h.get("command").and_then(|c| c.as_str()))
                        .filter(|c| !std::path::Path::new(c).exists())
                        .map(|c| c.to_string())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();

            let mcp_ok = cfg
                .get("mcp")
                .and_then(|m| m.get("servers"))
                .and_then(|s| s.get("agentbell"))
                .is_some();
            let skill_ok = paths::zcode_skill_dir()
                .map(|d| d.join("agentbell-notify").join("SKILL.md").exists())
                .unwrap_or(false);

            if count > 0 && enabled && missing_exe.is_empty() {
                json!({
                    "item": trf(CliKey::ItemAgentIntegration, &["ZCode"]),
                    "status": "pass",
                    "detail": trf(
                        CliKey::ZcodeDetailPass,
                        &[
                            &count.to_string(),
                            if mcp_ok { tr(CliKey::WordRegistered) } else { tr(CliKey::WordNotRegistered) },
                            if skill_ok { tr(CliKey::WordInstalled) } else { tr(CliKey::WordNotInstalled) },
                        ],
                    ),
                })
            } else if !missing_exe.is_empty() {
                json!({
                    "item": trf(CliKey::ItemAgentIntegration, &["ZCode"]),
                    "status": "fail",
                    "detail": trf(CliKey::ZcodeDetailMissingExe, &[&missing_exe.join(tr(CliKey::SepItems))]),
                    "fix": trf(CliKey::FixSetupThenInstall, &["zcode"]),
                })
            } else {
                json!({"item": trf(CliKey::ItemAgentIntegration, &["ZCode"]), "status": "warn", "detail": tr(CliKey::ZcodeDetailNotConnected), "fix": trf(CliKey::FixRunInstall, &["zcode"])})
            }
        }
        Err(e) => json!({"item": trf(CliKey::ItemAgentIntegration, &["ZCode"]), "status": "warn", "detail": e}),
    });

    if let Some(home) = paths::home_dir() {
        let cc_settings = home.join(".claude").join("settings.json");
        let cc_ok = std::fs::read_to_string(&cc_settings)
            .map(|raw| {
                raw.contains("agentbell")
                    && serde_json::from_str::<Value>(&raw)
                        .ok()
                        .and_then(|cfg| {
                            cfg.get("hooks").and_then(|h| h.as_object()).map(|events| {
                                events
                                    .values()
                                    .filter_map(|v| v.as_array())
                                    .flat_map(|arr| arr.iter())
                                    .filter_map(|e| e.get("hooks").and_then(|h| h.as_array()))
                                    .flatten()
                                    .filter_map(|h| h.get("command").and_then(|c| c.as_str()))
                                    .any(|c| c.contains("agentbell"))
                            })
                        })
                        .unwrap_or(false)
            })
            .unwrap_or(false);
        items.push(json!({
            "item": trf(CliKey::ItemAgentIntegration, &["Claude Code"]),
            "status": if cc_ok {"pass"} else {"warn"},
            "detail": cc_settings.to_string_lossy(),
            // 通过的项不需要修复建议：fix 字段只在未通过时给出。
            "fix": if cc_ok { Value::Null } else { json!(trf(CliKey::FixRunInstall, &["claudecode"])) },
        }));

        let qoder_registry = home
            .join(".qoder-cn")
            .join("plugins")
            .join("installed_plugins_v2.json");
        let qoder_ok = std::fs::read_to_string(&qoder_registry)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|v| {
                v.get("plugins")
                    .and_then(|p| p.get("agentbell@local"))
                    .map(|_| ())
            })
            .is_some();
        items.push(json!({
            "item": trf(CliKey::ItemAgentIntegration, &["Qoder CN"]),
            "status": if qoder_ok {"pass"} else {"warn"},
            "detail": qoder_registry.to_string_lossy(),
            "fix": if qoder_ok { Value::Null } else { json!(trf(CliKey::FixRunInstall, &["qodercn"])) },
        }));

        items.push(workbuddy_health(&home));

        let trae_home = home.join(".trae-cn");
        let trae_hooks = trae_home.join("hooks.json");
        let trae_hook_count = std::fs::read_to_string(&trae_hooks)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|cfg| cfg.get("hooks").and_then(|h| h.as_object()).cloned())
            .map(|events| {
                events
                    .values()
                    .filter_map(|v| v.as_array())
                    .flat_map(|arr| arr.iter())
                    .filter(|entry| {
                        entry
                            .get("hooks")
                            .and_then(|h| h.as_array())
                            .map(|hooks| {
                                hooks.iter().any(|hook| {
                                    hook.get("command")
                                        .and_then(|c| c.as_str())
                                        .map(|c| c.contains("--managed-by agentbell"))
                                        .unwrap_or(false)
                                })
                            })
                            .unwrap_or(false)
                    })
                    .count()
            })
            .unwrap_or(0);
        let trae_skill = trae_home
            .join("skills")
            .join("agentbell-notify")
            .join("SKILL.md")
            .exists();
        items.push(json!({
            "item": trf(CliKey::ItemAgentIntegration, &["Trae"]),
            "status": if trae_hook_count >= 3 && trae_skill {"pass"} else {"warn"},
            "detail": trf(
                CliKey::TraeDetail,
                &[
                    &trae_hooks.to_string_lossy(),
                    &trae_hook_count.to_string(),
                    if trae_skill { tr(CliKey::WordInstalled) } else { tr(CliKey::WordNotInstalled) },
                ],
            ),
            "fix": if trae_hook_count >= 3 && trae_skill { Value::Null } else { json!(trf(CliKey::FixRunInstall, &["trae"])) },
        }));
    }

    items.push(match codex_health::config_path() {
        Ok(config) => codex_health::check(&config),
        Err(error) => json!({"item": trf(CliKey::ItemAgentIntegration, &["Codex"]), "status": "warn", "detail": error}),
    });

    items.push(integrations::dsh_health());

    // 接入安全网（1.3 第 12 条）：接入备份是否存在、能否一键还原。
    items.push(integrations::backup_health());

    let writable = paths::ensure_dirs()
        .and_then(|_| std::fs::write(paths::data_dir().join("doctor.tmp"), b"ok"))
        .is_ok();
    items.push(json!({
        "item": tr(CliKey::ItemDataDir),
        "status": if writable {"pass"} else {"fail"},
        "detail": paths::data_dir().to_string_lossy(),
    }));

    let fails = items
        .iter()
        .filter(|i| i.get("status").and_then(|s| s.as_str()) == Some("fail"))
        .count();

    json!({
        "ok": fails == 0,
        "version": agentbell_core::VERSION,
        "generated_at": util::now_iso(),
        "items": items,
    })
}

fn print_doctor(report: &Value) {
    println!("{}", trf(CliKey::DoctorTitle, &[agentbell_core::VERSION]));
    if let Some(items) = report.get("items").and_then(|i| i.as_array()) {
        for item in items {
            let state = item.get("status").and_then(|s| s.as_str()).unwrap_or("?");
            let mark = match state {
                "pass" => tr(CliKey::DoctorPass),
                "warn" => tr(CliKey::DoctorWarn),
                _ => tr(CliKey::DoctorFail),
            };
            let name = item.get("item").and_then(|s| s.as_str()).unwrap_or("");
            let detail = item
                .get("detail")
                .map(|d| d.to_string())
                .unwrap_or_default();
            println!("[{mark}] {name}  {detail}");
            // 原始报错只是补充信息，放在结论下一行；通过时这一行也不出现。
            if let Some(error) = item.get("error") {
                println!(
                    "{}",
                    trf(CliKey::DoctorErrorLine, &[&error.to_string()])
                );
            }
            // 只有警告和失败才给修复建议；通过的项不再显示「修复：…」。
            if state != "pass" {
                if let Some(fix) = item
                    .get("fix")
                    .and_then(|f| f.as_str())
                    .filter(|f| !f.is_empty())
                {
                    println!("{}", trf(CliKey::DoctorFixLine, &[fix]));
                }
            }
        }
    }
    let _ = agent_display_name("zcode");
}
