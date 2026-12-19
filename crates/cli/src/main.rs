use agentbell_core::event::Event;
use agentbell_core::i18n::Lang;
use agentbell_core::lang_pref::lang;
use agentbell_core::{ipc, mapping, paths, session, usage, util};
use chrono::TimeZone;
use clap::{Parser, Subcommand};
use i18n_cli::{tr, trf, CliKey};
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
        #[arg(long, help = tr(CliKey::HelpHookEvent))]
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
        #[arg(long, help = tr(CliKey::HelpDryRun))]
        dry_run: bool,
        #[arg(long, help = tr(CliKey::HelpInstallDumpStdin))]
        dump_stdin: bool,
        #[arg(long, help = tr(CliKey::HelpInstallProfile))]
        profile: Option<String>,
    },
    #[command(about = tr(CliKey::HelpCmdUninstall))]
    Uninstall {
        #[arg(long)]
        agent: String,
        #[arg(long, help = tr(CliKey::HelpDryRun))]
        dry_run: bool,
        #[arg(long, help = tr(CliKey::HelpInstallProfile))]
        profile: Option<String>,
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
    Status {
        #[arg(long, help = tr(CliKey::HelpStatusShort))]
        short: bool,
    },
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
        #[arg(help = tr(CliKey::HelpMuteMinutes), value_name = "MINUTES")]
        minutes_pos: Option<u64>,
        #[arg(long, conflicts_with = "minutes_pos", help = tr(CliKey::HelpMuteMinutes))]
        minutes: Option<u64>,
    },
    #[command(about = tr(CliKey::HelpCmdUnmute))]
    Unmute,
    #[command(about = tr(CliKey::HelpCmdPause))]
    Pause,
    #[command(about = tr(CliKey::HelpCmdResume))]
    Resume,
    #[command(about = tr(CliKey::HelpCmdMeeting))]
    Meeting {
        #[arg(help = tr(CliKey::HelpMeetingMinutes), value_name = "MINUTES")]
        minutes_pos: Option<u64>,
        #[arg(long, conflicts_with = "minutes_pos", help = tr(CliKey::HelpMeetingMinutes))]
        minutes: Option<u64>,
    },
    #[command(about = tr(CliKey::HelpCmdTest))]
    Test,
    #[command(about = tr(CliKey::HelpCmdShow))]
    Show,
    #[command(about = tr(CliKey::HelpCmdRun))]
    Run {
        #[arg(long, help = tr(CliKey::HelpRunTitle))]
        title: Option<String>,
        #[arg(long, default_value = "generic", help = tr(CliKey::HelpRunAgent))]
        agent: String,
        #[arg(long, default_value_t = 0, help = tr(CliKey::HelpRunMinSecs))]
        min_secs: u64,
        #[arg(long, help = tr(CliKey::HelpRunOnlyOnFail))]
        only_on_fail: bool,
        #[arg(long, help = tr(CliKey::HelpRunCwd))]
        cwd: Option<String>,
        #[arg(
            required = true,
            trailing_var_arg = true,
            allow_hyphen_values = true,
            help = tr(CliKey::HelpRunCommand)
        )]
        command: Vec<String>,
    },
    #[command(about = tr(CliKey::HelpCmdHistory))]
    History {
        #[arg(long, help = tr(CliKey::HelpHistoryAgent))]
        agent: Option<String>,
        #[arg(long, help = tr(CliKey::HelpHistoryProject))]
        project: Option<String>,
        #[arg(long, help = tr(CliKey::HelpHistoryLevel))]
        level: Option<u8>,
        #[arg(long, help = tr(CliKey::HelpHistoryKeyword))]
        keyword: Option<String>,
        #[arg(long, help = tr(CliKey::HelpHistoryDays))]
        days: Option<u32>,
        #[arg(long, default_value_t = 20, help = tr(CliKey::HelpHistoryLimit))]
        limit: usize,
        #[arg(long)]
        json: bool,
        #[arg(long, conflicts_with_all = ["export_json", "repair"], help = tr(CliKey::HelpHistoryExportCsv))]
        export_csv: Option<PathBuf>,
        #[arg(long, conflicts_with_all = ["export_csv", "repair"], help = tr(CliKey::HelpHistoryExportJson))]
        export_json: Option<PathBuf>,
        #[arg(long, conflicts_with_all = ["export_csv", "export_json"], help = tr(CliKey::HelpHistoryRepair))]
        repair: bool,
        #[arg(long, help = tr(CliKey::HelpHistoryYes))]
        yes: bool,
    },
    #[command(about = tr(CliKey::HelpCmdStats))]
    Stats {
        #[arg(long, default_value_t = 7, help = tr(CliKey::HelpStatsDays))]
        days: u32,
        #[arg(long)]
        json: bool,
    },
    #[command(about = tr(CliKey::HelpCmdSnooze))]
    Snooze {
        #[arg(help = tr(CliKey::HelpSnoozeMinutes), value_name = "MINUTES")]
        minutes_pos: Option<u64>,
        #[arg(long, conflicts_with = "minutes_pos", help = tr(CliKey::HelpSnoozeMinutes))]
        minutes: Option<u64>,
        #[arg(long, help = tr(CliKey::HelpSnoozeId))]
        id: Option<String>,
    },
    #[command(about = tr(CliKey::HelpCmdDigest))]
    Digest {
        #[arg(long, default_value_t = 7, help = tr(CliKey::HelpDigestDays))]
        days: u32,
        #[arg(long, help = tr(CliKey::HelpDigestAgent))]
        agent: Option<String>,
        #[arg(long, help = tr(CliKey::HelpDigestProject))]
        project: Option<String>,
        #[arg(long, help = tr(CliKey::HelpDigestOut))]
        out: Option<PathBuf>,
    },
    #[command(about = tr(CliKey::HelpCmdWait))]
    Wait {
        #[arg(long, default_value_t = 300, help = tr(CliKey::HelpWaitTimeout))]
        timeout: u64,
        #[arg(long, default_value_t = 2, help = tr(CliKey::HelpWaitInterval))]
        interval: u64,
    },
    #[command(about = tr(CliKey::HelpCmdWake))]
    Wake {
        #[arg(long, help = tr(CliKey::HelpWakeId))]
        id: Option<String>,
    },
    #[command(about = tr(CliKey::HelpCmdSpool))]
    Spool {
        #[arg(long, help = tr(CliKey::HelpSpoolClear))]
        clear: bool,
        #[arg(long, help = tr(CliKey::HelpSpoolYes))]
        yes: bool,
        #[arg(long)]
        json: bool,
    },
    #[command(about = tr(CliKey::HelpCmdLogs))]
    Logs {
        #[arg(long, default_value_t = 40, help = tr(CliKey::HelpLogsLines))]
        lines: usize,
        #[arg(long, conflicts_with = "clear", help = tr(CliKey::HelpLogsPath))]
        path: bool,
        #[arg(long, conflicts_with = "clear", help = tr(CliKey::HelpLogsGrep))]
        grep: Option<String>,
        #[arg(long, help = tr(CliKey::HelpLogsJson))]
        json: bool,
        #[arg(long, conflicts_with_all = ["path", "grep"], help = tr(CliKey::HelpLogsClear))]
        clear: bool,
        #[arg(long, help = tr(CliKey::HelpLogsYes))]
        yes: bool,
    },
    #[command(about = tr(CliKey::HelpCmdConfig))]
    Config {
        #[arg(long)]
        json: bool,
        #[arg(long, conflicts_with = "import", help = tr(CliKey::HelpConfigExport))]
        export: Option<PathBuf>,
        #[arg(long, conflicts_with = "export", help = tr(CliKey::HelpConfigImport))]
        import: Option<PathBuf>,
        #[arg(long, help = tr(CliKey::HelpConfigYes))]
        yes: bool,
    },
    #[command(about = tr(CliKey::HelpCmdBackups))]
    Backups {
        #[arg(long)]
        json: bool,
    },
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
            let ev = match build_cli_notify_event(
                &agent,
                &event,
                title.as_deref(),
                message.as_deref(),
                session_id.as_deref(),
                cwd.as_deref(),
            ) {
                Ok(ev) => ev,
                Err(msg) => {
                    eprintln!("{msg}");
                    std::process::exit(1);
                }
            };
            let result = deliver(ev);
            println!(
                "{}",
                serde_json::to_string_pretty(&result).unwrap_or_default()
            );
            let ok = result.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let queued = result
                .get("queued")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !ok && !queued {
                std::process::exit(1);
            }
        }
        Cmd::Install {
            agent,
            dry_run,
            dump_stdin,
            profile,
        } => match install(&agent, dry_run, dump_stdin, profile.as_deref()) {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => {
                eprintln!("{}", trf(CliKey::ErrInstallFailed, &[&e.to_string()]));
                std::process::exit(1);
            }
        },
        Cmd::Uninstall {
            agent,
            dry_run,
            profile,
        } => match uninstall(&agent, dry_run, profile.as_deref()) {
            Ok(v) => {
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
                if v.get("ok").and_then(Value::as_bool) == Some(false) {
                    std::process::exit(1);
                }
            }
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
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_default()
                );
            } else {
                print_doctor(&report);
            }
            if report.get("ok").and_then(Value::as_bool) != Some(true) {
                std::process::exit(1);
            }
        }
        Cmd::Ack => send_cli_command("ack", json!({})),
        Cmd::List => send_cli_command("list", json!({})),
        // 三区工作台：open 子命令打开主界面并落到指定视图/页签；页签可选，
        // 只在 list 视图下有意义（其他视图忽略）。
        Cmd::Open { view, tab } => send_cli_command("open", json!({ "view": view, "tab": tab })),
        Cmd::AckOne { id } => send_cli_command("ack_one", json!({ "target_id": id })),
        Cmd::Mute {
            minutes_pos,
            minutes,
        } => {
            let mins = minutes_pos.or(minutes).unwrap_or(30);
            send_cli_command("mute", json!({ "minutes": mins }));
        }
        Cmd::Unmute => send_cli_command("unmute", json!({})),
        Cmd::Pause => send_cli_command("pause", json!({ "paused": true })),
        Cmd::Resume => send_cli_command("pause", json!({ "paused": false })),
        Cmd::Meeting {
            minutes_pos,
            minutes,
        } => {
            let mins = minutes_pos.or(minutes).unwrap_or(60);
            send_cli_command("meeting", json!({ "minutes": mins }));
        }
        Cmd::Test => send_cli_command("test", json!({})),
        Cmd::Show => send_cli_command("show", json!({})),
        Cmd::Run {
            title,
            agent,
            min_secs,
            only_on_fail,
            cwd,
            command,
        } => {
            let code = run_wrapped_command(
                &command,
                title.as_deref(),
                &agent,
                min_secs,
                only_on_fail,
                cwd.as_deref(),
            );
            std::process::exit(code);
        }
        Cmd::History {
            agent,
            project,
            level,
            keyword,
            days,
            limit,
            json: as_json,
            export_csv,
            export_json,
            repair,
            yes,
        } => {
            let code = run_history_cmd(&HistoryCmdArgs {
                agent: agent.as_deref(),
                project: project.as_deref(),
                level,
                keyword: keyword.as_deref(),
                days,
                limit,
                as_json,
                export_csv: export_csv.as_deref(),
                export_json: export_json.as_deref(),
                repair,
                yes,
            });
            if code != 0 {
                std::process::exit(code);
            }
        }
        Cmd::Stats {
            days,
            json: as_json,
        } => {
            run_stats_cmd(days, as_json);
        }
        Cmd::Snooze {
            minutes_pos,
            minutes,
            id,
        } => {
            let mins = minutes_pos.or(minutes).unwrap_or(5);
            if mins == 0 || mins > 1440 {
                eprintln!("{}", trf(CliKey::SnoozeBadMinutes, &[&mins.to_string()]));
                std::process::exit(1);
            }
            let mut body = json!({ "minutes": mins });
            if let Some(target) = id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                body["target_id"] = json!(target);
            }
            send_cli_command("snooze", body);
        }
        Cmd::Digest {
            days,
            agent,
            project,
            out,
        } => {
            run_digest_cmd(days, agent.as_deref(), project.as_deref(), out.as_deref());
        }
        Cmd::Wait { timeout, interval } => {
            let code = run_wait_cmd(timeout, interval);
            if code != 0 {
                std::process::exit(code);
            }
        }
        Cmd::Wake { id } => {
            let mut body = json!({});
            if let Some(target) = id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                body["target_id"] = json!(target);
            }
            send_cli_command("wake", body);
        }
        Cmd::Spool {
            clear,
            yes,
            json: as_json,
        } => {
            let code = run_spool_cmd(clear, yes, as_json);
            if code != 0 {
                std::process::exit(code);
            }
        }
        Cmd::Logs {
            lines,
            path,
            grep,
            json: as_json,
            clear,
            yes,
        } => {
            let code = run_logs_cmd(lines, path, grep.as_deref(), as_json, clear, yes);
            if code != 0 {
                std::process::exit(code);
            }
        }
        Cmd::Config {
            json: as_json,
            export,
            import,
            yes,
        } => {
            let code = run_config_cmd(as_json, export.as_deref(), import.as_deref(), yes);
            if code != 0 {
                std::process::exit(code);
            }
        }
        Cmd::Backups { json: as_json } => {
            let code = run_backups_cmd(as_json);
            if code != 0 {
                std::process::exit(code);
            }
        }
        Cmd::Quit => match runtime().block_on(ipc::send_command("quit", json!({}))) {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => eprintln!("{}", trf(CliKey::ErrDaemonNotRunning, &[&e.to_string()])),
        },
        Cmd::Status { short } => {
            if !short {
                send_cli_command("status", json!({}));
            } else {
                match runtime().block_on(ipc::send_command("status", json!({}))) {
                    Ok(v) => {
                        if v.get("ok").and_then(Value::as_bool) == Some(false) {
                            eprintln!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
                            std::process::exit(1);
                        }
                        println!("{}", format_status_short(&v, lang()));
                    }
                    Err(e) => {
                        eprintln!("{}", trf(CliKey::ErrDaemonUnreachable, &[&e.to_string()]));
                        std::process::exit(1);
                    }
                }
            }
        }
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
                        serde_json::to_string_pretty(&usage_snapshot_json(&snapshot, now))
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

fn send_cli_command(action: &str, payload: Value) {
    match runtime().block_on(ipc::send_command(action, payload)) {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            if v.get("ok").and_then(Value::as_bool) == Some(false) {
                std::process::exit(1);
            }
        }
        Err(e) => {
            eprintln!("{}", trf(CliKey::ErrDaemonUnreachable, &[&e.to_string()]));
            std::process::exit(1);
        }
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime")
}

fn usage_snapshot_json(snapshot: &usage::QuotaSnapshot, now_unix: i64) -> Value {
    json!({
        "agent": snapshot.agent,
        "observed_at": snapshot.observed_at,
        "windows": snapshot.windows.iter().map(|w| json!({
            "label": w.label,
            "window_minutes": w.window_minutes,
            "used_percent": usage::effective_used_percent(w, now_unix),
            "remaining_percent": usage::remaining_percent(w, now_unix),
            "resets_at": w.resets_at,
            "resets_at_iso": chrono::Local
                .timestamp_opt(w.resets_at, 0)
                .earliest()
                .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, false))
                .unwrap_or_default(),
        })).collect::<Vec<_>>(),
    })
}

/// 「usage」子命令的人类可读输出：每个窗口一行已用/剩余/倒计时/重置时刻。
fn print_usage_summary(snapshot: &usage::QuotaSnapshot, now_unix: i64) {
    // 快照时间转成本地时间展示（会话文件里存的是带时区的 UTC 时刻）。
    let observed = chrono::DateTime::parse_from_rfc3339(&snapshot.observed_at)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%m-%d %H:%M")
                .to_string()
        })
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
            .earliest()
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
                    &format!("{:.0}", usage::effective_used_percent(window, now_unix)),
                    &remaining.to_string(),
                    &reset_text,
                ],
            )
        );
    }
}

fn read_stdin_bounded(max_bytes: u64, timeout: std::time::Duration) -> String {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = std::io::stdin().take(max_bytes).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    let bytes = rx.recv_timeout(timeout).unwrap_or_default();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn sanitize_filename_token(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(32)
        .collect();
    if clean.is_empty() {
        "agent".into()
    } else {
        clean
    }
}

const MAX_HOST_CONFIG_BYTES: u64 = 4 * 1024 * 1024;

fn run_hook(agent: &str, event: &str, dump_stdin: bool) {
    let agent = {
        let a = agent.trim().to_ascii_lowercase();
        if a.is_empty() {
            "generic".to_string()
        } else {
            a
        }
    };
    let event = event.trim().to_ascii_lowercase();
    const MAX_HOOK_STDIN_BYTES: u64 = 4 * 1024 * 1024;
    let raw = read_stdin_bounded(MAX_HOOK_STDIN_BYTES, std::time::Duration::from_secs(2));

    if dump_stdin {
        let _ = paths::ensure_dirs();
        let safe_agent = sanitize_filename_token(&agent);
        let file = paths::logs_dir().join(format!(
            "payload-{}-{}-{}.json",
            safe_agent,
            chrono::Local::now().format("%Y%m%d-%H%M%S%.3f"),
            uuid::Uuid::new_v4().simple()
        ));
        let _ = util::atomic_write(&file, raw.as_bytes());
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
    if let Some(ev) = mapping::map_event(&agent, &event, &payload, cached.as_ref()) {
        let _ = deliver(ev);
    }
    // hook 模式下 stdout 必须保持为空，避免被智能体当作结构化输出解析。
}

fn normalize_cli_agent(agent: &str) -> String {
    const MAX_ID_LEN: usize = 128;
    let trimmed = agent.trim();
    if trimmed.is_empty() {
        "generic".to_string()
    } else {
        util::truncate(&trimmed.to_ascii_lowercase(), MAX_ID_LEN)
    }
}

fn build_cli_notify_event(
    agent: &str,
    event: &str,
    title: Option<&str>,
    message: Option<&str>,
    session_id: Option<&str>,
    cwd: Option<&str>,
) -> Result<Event, String> {
    const MAX_ID_LEN: usize = 128;
    let event_norm = event.trim().to_ascii_lowercase();
    if !matches!(
        event_norm.as_str(),
        "completed" | "needs_input" | "error" | "notify" | "usage"
    ) {
        return Err(trf(CliKey::ErrInvalidEvent, &[event]));
    }
    let clean_agent = normalize_cli_agent(agent);
    let clean_cwd = cwd
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let clean_title = title
        .map(|t| util::title_hint(t, 40))
        .filter(|s| !s.trim().is_empty())
        .or_else(|| clean_cwd.as_deref().map(util::project_name));
    let clean_session = session_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| util::truncate(s, MAX_ID_LEN))
        .or_else(|| Some(format!("adhoc-cli-{}", uuid::Uuid::new_v4().simple())));
    let clean_msg = message
        .map(|m| util::truncate(&util::clean_text(m), 200))
        .filter(|s| !s.is_empty());
    let mut ev = Event::new(&clean_agent, &event_norm, "cli");
    ev.session_id = clean_session;
    ev.title_hint = clean_title;
    ev.cwd = clean_cwd;
    ev.message = clean_msg;
    ev.pid = Some(std::process::id());
    Ok(ev)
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
        Ok(data) => util::atomic_write(&path, &data).is_ok(),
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
                let has_marker = hook
                    .get("args")
                    .and_then(|a| a.as_array())
                    .map(|args| {
                        args.windows(2).any(|w| {
                            w[0].as_str() == Some("--managed-by")
                                && w[1].as_str() == Some("agentbell")
                        })
                    })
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
    util::files_equal(a, b)
}

fn setup(no_autostart: bool) -> Result<Value, String> {
    let target = paths::install_dir();
    std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;

    let source = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .parent()
        .map(|p| p.to_path_buf())
        .ok_or_else(|| tr(CliKey::ErrLocateExeDir).to_string())?;

    // 先清理上次更新留下的陈旧 *.old 文件（仍在占用中的会静默跳过）。
    if let Ok(entries) = std::fs::read_dir(&target) {
        for entry in entries.flatten() {
            if !entry.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
                continue;
            }
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("old") {
                let _ = std::fs::remove_file(&p);
            }
        }
    }

    // 只有守护进程本体有变化时才请旧实例退出，更新 CLI/MCP 不打断托盘后台。
    let daemon_name = paths::daemon_exe_name();
    let daemon_from = source.join(daemon_name);
    let target_exe = target.join(daemon_name);
    if daemon_from.exists() && target_exe.exists() && !files_identical(&daemon_from, &target_exe) {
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
        if files_identical(&from, &to) {
            skipped.push(name);
            continue;
        }
        if std::fs::copy(&from, &to).is_err() {
            let old = target.join(format!("{name}.old"));
            let _ = std::fs::remove_file(&old);
            std::fs::rename(&to, &old)
                .map_err(|e| trf(CliKey::ErrCopyFailed, &[name, &e.to_string()]))?;
            if let Err(e) = std::fs::copy(&from, &to) {
                let _ = std::fs::rename(&old, &to);
                return Err(trf(
                    CliKey::ErrReplaceFailedOldKept,
                    &[name, &e.to_string()],
                ));
            }
        }
        copied.push(name);
    }
    if copied.is_empty() && skipped.is_empty() {
        return Err(tr(CliKey::ErrNoInstallableExe).into());
    }

    let mut autostart = false;
    if !no_autostart {
        let exe = target.join(paths::daemon_exe_name());
        if exe.exists() {
            agentbell_core::autostart::write_run_value(&exe)
                .map_err(|e| trf(CliKey::ErrAutostartWriteFailed, &[&e]))?;
            autostart = true;
        }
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

fn install(
    agent: &str,
    dry_run: bool,
    dump_stdin: bool,
    profile: Option<&str>,
) -> Result<Value, String> {
    match agent {
        "zcode" => install_zcode(dry_run, dump_stdin),
        "claudecode" => integrations::install_claudecode(dry_run),
        "qodercn" | "qoder" => integrations::install_qoder(dry_run),
        "workbuddy" => integrations::install_workbuddy(dry_run),
        "codex" => integrations::install_codex(dry_run),
        "trae" | "trae-cn" => integrations::install_trae(dry_run),
        "dsh" => integrations::install_dsh(dry_run, profile),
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
        Err(trf(
            CliKey::ErrExeNotFoundTried,
            &[exe_name, &sibling.display().to_string()],
        ))
    }
}

fn install_zcode(dry_run: bool, dump_stdin: bool) -> Result<Value, String> {
    let config_path = zcode_config_path()?;
    let raw = util::read_bounded_string(&config_path, MAX_HOST_CONFIG_BYTES)
        .map_err(|e| e.to_string())?;
    let original_cfg: Value = serde_json::from_str(&raw)
        .map_err(|e| trf(CliKey::ErrConfigInvalidJson, &[&e.to_string()]))?;
    let mut cfg = original_cfg.clone();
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
    hooks_obj.entry("timeoutMs").or_insert_with(|| json!(5000));

    // 链式转发检测（1.3 第 12 条）：用户已有的通知 hook 原样保留，
    // AgentBell 条目追加在其后，不覆盖。在改动之前先数一遍。
    let user_hooks = hooks_obj
        .get("events")
        .map(|events| {
            integrations::count_user_hook_entries(
                events,
                &[
                    "UserPromptSubmit",
                    "Stop",
                    "PermissionRequest",
                    "PostToolUseFailure",
                ],
                is_managed_entry,
            )
        })
        .unwrap_or(0);
    if user_hooks > 0 {
        changes.push(trf(CliKey::ChangeUserHooksKept, &[&user_hooks.to_string()]));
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

    let skill_target =
        paths::zcode_skill_dir().map(|d| d.join("agentbell-notify").join("SKILL.md"));
    if skill_target.is_some() {
        changes.push(trf(
            CliKey::ChangeSkillWritten,
            &["agentbell-notify", "~/.zcode/skills"],
        ));
    }

    let rendered = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
    if dry_run {
        let mut out = json!({
            "ok": true,
            "dry_run": true,
            "agent": "zcode",
            "path": config_path.to_string_lossy(),
            "changes": changes,
            "hooks": cfg.get("hooks").cloned().unwrap_or(Value::Null),
        });
        if let Some(mcp_exe) = has_mcp {
            out["mcp"] = json!(mcp_exe.to_string_lossy());
        }
        if skill_target.is_some() {
            out["skill"] = json!("agentbell-notify");
        }
        return Ok(out);
    }

    let mut backed_up: Option<PathBuf> = None;
    let mut skill_installed = false;
    if cfg != original_cfg {
        backed_up = integrations::backup_to_data_dir("zcode", &config_path)?;
        util::atomic_write(&config_path, rendered.as_bytes())
            .map_err(|e| trf(CliKey::ErrWriteFailed, &[&e.to_string()]))?;
    }

    // 技能包：~/.zcode/skills 自动发现，无需登记。
    if let Some(target) = skill_target {
        util::atomic_write(&target, skill_markdown().as_bytes())
            .map_err(|e| trf(CliKey::ErrWriteSkillFailed, &[&e.to_string()]))?;
        skill_installed = true;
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
        out["dump_hint"] = json!(trf(
            CliKey::DumpHintZcode,
            &[&paths::logs_dir().to_string_lossy()]
        ));
    }
    if let Some(mcp_exe) = has_mcp {
        out["mcp"] = json!(mcp_exe.to_string_lossy());
    }
    if skill_installed {
        out["skill"] = json!("agentbell-notify");
    }
    Ok(out)
}

fn uninstall(agent: &str, dry_run: bool, profile: Option<&str>) -> Result<Value, String> {
    match agent {
        "zcode" => uninstall_zcode(agent, dry_run),
        "claudecode" => integrations::uninstall_claudecode(dry_run),
        "qodercn" | "qoder" => integrations::uninstall_qoder(dry_run),
        "workbuddy" => integrations::uninstall_workbuddy(dry_run),
        "codex" => integrations::uninstall_codex(dry_run),
        "trae" | "trae-cn" => integrations::uninstall_trae(dry_run),
        "dsh" => integrations::uninstall_dsh(dry_run, profile),
        other => Err(trf(CliKey::ErrAgentUnsupported, &[other])),
    }
}

fn uninstall_zcode(agent: &str, dry_run: bool) -> Result<Value, String> {
    if agent != "zcode" {
        return Err(trf(CliKey::ErrAgentUnsupported, &[agent]));
    }
    let config_path = paths::zcode_cli_dir().map(|dir| dir.join("config.json"));

    let mut restored: Vec<PathBuf> = Vec::new();
    let mut restore_note = String::new();
    match integrations::restore_from_backup("zcode", dry_run) {
        Ok(report) => {
            restored = report.restored.into_iter().map(|(p, _)| p).collect();
            for original in &report.skipped {
                restore_note.push_str(&trf(
                    CliKey::NoteBackupExpired,
                    &[&original.display().to_string()],
                ));
            }
        }
        Err(e) => {
            restore_note = trf(CliKey::NoteRestoreInterrupted, &[&e]);
        }
    }
    let config_reverted = !restored.is_empty();

    let mut removed = 0usize;
    let mut mcp_removed = false;
    if let Some(ref cfg_path) = config_path {
        if cfg_path.exists() {
            // 纵深防御：即使已从备份还原，也再核对并剥离仍残留的托管 hooks 与 MCP 条目。
            let raw = util::read_bounded_string(cfg_path, MAX_HOST_CONFIG_BYTES)
                .map_err(|e| e.to_string())?;
            let mut cfg: Value = serde_json::from_str(&raw)
                .map_err(|e| trf(CliKey::ErrConfigInvalidJson, &[&e.to_string()]))?;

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

            if !dry_run && (removed > 0 || mcp_removed) {
                let rendered = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
                util::atomic_write(cfg_path, rendered.as_bytes())
                    .map_err(|e| trf(CliKey::ErrWriteFailed, &[&e.to_string()]))?;
            }
        }
    }

    let mut skill_removed = false;
    if let Some(skill_dir) = paths::zcode_skill_dir() {
        let target = skill_dir.join("agentbell-notify");
        if target.exists() {
            if dry_run {
                skill_removed = true;
            } else {
                std::fs::remove_dir_all(&target).map_err(|e| {
                    trf(
                        CliKey::ErrDeleteDirFailed,
                        &[&target.display().to_string(), &e.to_string()],
                    )
                })?;
                skill_removed = true;
            }
        }
    }

    let display_path = config_path
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !config_reverted && removed == 0 && !mcp_removed && !skill_removed && restore_note.is_empty()
    {
        let mut out = json!({"ok": true, "agent": "zcode", "removed": 0, "note": tr(CliKey::NoteNoManagedEntries)});
        if dry_run {
            out["dry_run"] = json!(true);
        }
        return Ok(out);
    }

    let mut out = json!({
        "ok": true,
        "agent": "zcode",
        "path": display_path,
        "removed": removed,
        "mcp_removed": mcp_removed,
        "skill_removed": skill_removed,
        "action": tr(CliKey::ActionNewZcodeSessionApply)
    });
    if dry_run {
        out["dry_run"] = json!(true);
    }
    if config_reverted {
        out["restored"] = json!(restored
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect::<Vec<_>>());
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

/// 路径文本归一化：展开真实路径（若存在）、全小写、正反斜杠统一、剥离 `\\?\` 前缀与尾斜杠。
fn norm_path_text(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    stripped
        .to_lowercase()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_string()
}

/// child 是否位于 parent 目录里（存在时先解析规范路径，大小写不敏感）。
fn is_inside_dir(child: &Path, parent: &Path) -> bool {
    let child_eff = child.canonicalize().unwrap_or_else(|_| child.to_path_buf());
    let parent_eff = parent
        .canonicalize()
        .unwrap_or_else(|_| parent.to_path_buf());
    let p = norm_path_text(&parent_eff);
    !p.is_empty() && norm_path_text(&child_eff).starts_with(&format!("{p}\\"))
}

/// 从 Run 注册表值中提取程序路径（支持带引号路径与尾随参数）。
fn registered_program(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        let path = rest[..end].trim();
        (!path.is_empty()).then_some(path)
    } else {
        let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
        let path = trimmed[..end].trim();
        (!path.is_empty()).then_some(path)
    }
}

/// 自启登记的值是否指向本次要删的安装目录里的后台程序。
/// 大小写不敏感、容忍首尾引号与尾随参数；空值与没登记都算不指向。
fn autostart_points_here(value: Option<&str>, install_dir: &Path, daemon_exe: &str) -> bool {
    let Some(cleaned) = value.and_then(registered_program) else {
        return false;
    };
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
    let autostart =
        if autostart_points_here(input.autostart_value.as_deref(), &input.install_dir, daemon) {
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
        lines.push(trf(
            CliKey::UaDeleteDataDir,
            &[&paths::data_dir().to_string_lossy()],
        ));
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
#[cfg(all(windows, test))]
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

/// 读取跨平台开机自启登记的当前值（Windows 注册表 / macOS plist / Linux desktop）。
fn read_autostart_value() -> Option<String> {
    agentbell_core::autostart::read_run_value().ok().flatten()
}

/// 数据目录 backups/ 里是否还有真实备份文件（遇到无权限读取时保守视为有备份，避免误删）。
#[cfg_attr(not(windows), allow(dead_code))]
fn data_dir_has_backups() -> bool {
    let root = paths::backups_dir();
    if !root.exists() {
        return false;
    }
    let entries = match std::fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return false,
        Err(_) => return true,
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return true;
        };
        let path = entry.path();
        if path.is_file() {
            return true;
        }
        if path.is_dir() {
            match std::fs::read_dir(&path) {
                Ok(sub) => {
                    for sub_entry in sub {
                        let Ok(sub_entry) = sub_entry else {
                            return true;
                        };
                        if sub_entry.path().is_file() {
                            return true;
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return true,
            }
        }
    }
    false
}

fn remaining_local_plugins(data_dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for rel in ["plugins/dsh", "marketplaces/codex"] {
        let p = data_dir.join(rel);
        if p.exists() {
            found.push(rel.to_string());
        }
    }
    found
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

/// 收尾命令文本（纯函数）：等待并最多重试 3 次删除改名文件，再尝试移除空安装目录。
/// rmdir 不带 /s：目录里若还有删不掉的残留，不强删；路径中的 `%` 转义成 `%%` 防止被 cmd 展开。
fn late_cleanup_script(leftover: &Path, install_dir: &Path) -> String {
    let esc_leftover = leftover.display().to_string().replace('%', "%%");
    let esc_dir = install_dir.display().to_string().replace('%', "%%");
    format!(
        "for /L %i in (1,1,3) do (if exist \"{leftover}\" (ping -n 3 127.0.0.1 >nul & del /f /q \"{leftover}\")) & rmdir /q \"{dir}\"",
        leftover = esc_leftover,
        dir = esc_dir,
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
        .current_dir(std::env::temp_dir())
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
    #[cfg(windows)]
    {
        run_uninstall_app_windows(dry_run, yes, purge_data)
    }
    #[cfg(not(windows))]
    {
        run_uninstall_app_unix(dry_run, yes, purge_data)
    }
}

/// macOS / Linux 卸载流程：可直接删除运行中的程序文件，无需自我改名与延迟清理脚本。
#[cfg(not(windows))]
fn run_uninstall_app_unix(dry_run: bool, yes: bool, purge_data: bool) -> Result<Value, String> {
    let install_dir = paths::install_dir();
    let data_dir = paths::data_dir();
    let input = UninstallAppInput {
        current_exe: None,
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
    let mut purge_refused = decision.purge_refused;
    for action in decision.actions.clone() {
        match action {
            UninstallAppAction::RemoveAutostart => {
                agentbell_core::autostart::delete_run_value()
                    .map_err(|e| trf(CliKey::ErrAutostartDeleteFailed, &[&e]))?;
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
                notes.push(tr(CliKey::UaStopBridgesUnixNote).to_string());
            }
            UninstallAppAction::RenameSelf { .. } => {}
            UninstallAppAction::DeleteInstallDir { .. } => {
                if !install_dir.exists() {
                    notes.push(tr(CliKey::UaInstallDirMissing).to_string());
                } else {
                    if let Err(e) = std::fs::remove_dir_all(&install_dir) {
                        if e.kind() != std::io::ErrorKind::NotFound {
                            residual = Some(vec![install_dir.to_string_lossy().to_string()]);
                            notes.push(trf(
                                CliKey::UaDeletePartial,
                                &[&install_dir.to_string_lossy()],
                            ));
                        }
                    }
                    executed.push(trf(
                        CliKey::UaDeleteInstallDir,
                        &[&install_dir.to_string_lossy()],
                    ));
                }
            }
            UninstallAppAction::DeleteDataDir => {
                let active_plugins = remaining_local_plugins(&data_dir);
                if data_dir_has_backups() {
                    purge_refused = true;
                    notes.push(tr(CliKey::UaPurgeRefused).to_string());
                } else if !active_plugins.is_empty() {
                    purge_refused = true;
                    notes.push(trf(
                        CliKey::UaPurgeWarnPlugins,
                        &[&active_plugins.join(tr(CliKey::SepItems))],
                    ));
                } else if let Err(e) = std::fs::remove_dir_all(&data_dir) {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        return Err(trf(
                            CliKey::ErrDeleteDirFailed,
                            &[&data_dir.to_string_lossy(), &e.to_string()],
                        ));
                    }
                } else {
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
        "purge_refused": purge_refused,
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
    let mut purge_refused = decision.purge_refused;
    for action in decision.actions.clone() {
        match action {
            UninstallAppAction::RemoveAutostart => {
                agentbell_core::autostart::delete_run_value()
                    .map_err(|e| trf(CliKey::ErrAutostartDeleteFailed, &[&e]))?;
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
                            notes.push(trf(
                                CliKey::UaDeletePartial,
                                &[&remaining.join(tr(CliKey::SepItems))],
                            ));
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
                // 动手前再核一遍备份与仍在使用的本地插件目录。
                let active_plugins = remaining_local_plugins(&data_dir);
                if data_dir_has_backups() {
                    purge_refused = true;
                    notes.push(tr(CliKey::UaPurgeRefused).to_string());
                } else if !active_plugins.is_empty() {
                    purge_refused = true;
                    notes.push(trf(
                        CliKey::UaPurgeWarnPlugins,
                        &[&active_plugins.join(tr(CliKey::SepItems))],
                    ));
                } else if let Err(e) = std::fs::remove_dir_all(&data_dir) {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        return Err(trf(
                            CliKey::ErrDeleteDirFailed,
                            &[&data_dir.to_string_lossy(), &e.to_string()],
                        ));
                    }
                } else {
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
        "purge_refused": purge_refused,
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
    let registered = util::read_bounded_string(&registry, MAX_HOST_CONFIG_BYTES)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .map(|v| {
            v.get("plugins")
                .and_then(|p| p.get("agentbell@agentbell-local"))
                .is_some()
        })
        .unwrap_or(false);
    checks.push((
        tr(CliKey::WbItemPluginRegistered),
        registered,
        registry.to_string_lossy().to_string(),
    ));

    let settings = base.join("settings.json");
    let enabled = util::read_bounded_string(&settings, MAX_HOST_CONFIG_BYTES)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .map(|v| {
            v.get("enabledPlugins")
                .and_then(|p| p.get("agentbell@agentbell-local"))
                .and_then(|e| e.as_bool())
                == Some(true)
        })
        .unwrap_or(false);
    checks.push((
        tr(CliKey::WbItemPluginEnabled),
        enabled,
        "enabledPlugins".into(),
    ));

    let known = plugins.join("known_marketplaces.json");
    let market_ok = util::read_bounded_string(&known, MAX_HOST_CONFIG_BYTES)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .map(|v| v.get("agentbell-local").is_some())
        .unwrap_or(false);
    checks.push((
        tr(CliKey::WbItemLocalMarket),
        market_ok,
        "agentbell-local".into(),
    ));

    let hooks_path = plugin_root.join("hooks").join("hooks.json");
    let hook_count = util::read_bounded_string(&hooks_path, MAX_HOST_CONFIG_BYTES)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v.get("hooks").and_then(|h| h.as_object()).map(|o| o.len()))
        .unwrap_or(0);
    checks.push((
        tr(CliKey::WbItemHookEvents),
        hook_count >= 6,
        trf(CliKey::WbHookEventsDetail, &[&hook_count.to_string()]),
    ));

    let cli = plugin_root.join(paths::cli_exe_name());
    let cli_ok = cli.is_file();
    checks.push((
        tr(CliKey::CodexItemHookCli),
        cli_ok,
        cli.to_string_lossy().to_string(),
    ));

    let mcp_config = base.join("mcp.json");
    let mcp_ok = util::read_bounded_string(&mcp_config, MAX_HOST_CONFIG_BYTES)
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
    checks.push((
        tr(CliKey::WbItemMcpService),
        mcp_ok,
        mcp_config.to_string_lossy().to_string(),
    ));

    let skill = base
        .join("skills")
        .join("agentbell-notify")
        .join("SKILL.md");
    let skill_ok = skill.exists();
    checks.push((
        tr(CliKey::WbItemSkill),
        skill_ok,
        skill.to_string_lossy().to_string(),
    ));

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
            &[
                &passed.to_string(),
                &total.to_string(),
                &hook_count.to_string(),
            ],
        )
    } else {
        trf(
            CliKey::WbSomeFailed,
            &[
                &passed.to_string(),
                &total.to_string(),
                &missing.join(tr(CliKey::SepItems)),
            ],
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

    let install_dir = paths::install_dir();
    let install_ok = install_dir.join(paths::daemon_exe_name()).is_file()
        && install_dir.join(paths::cli_exe_name()).is_file();
    items.push(json!({
        "item": tr(CliKey::ItemInstallDir),
        "status": if install_ok { "pass" } else { "warn" },
        "detail": install_dir.to_string_lossy(),
        "fix": if install_ok { String::new() } else { "agentbell-cli setup".to_string() },
    }));

    let config = zcode_config_path();
    items.push(match config {
        Ok(path) => {
            let raw = util::read_bounded_string(&path, MAX_HOST_CONFIG_BYTES).unwrap_or_default();
            match serde_json::from_str::<Value>(&raw) {
                Err(err) => json!({
                    "item": trf(CliKey::ItemAgentIntegration, &["ZCode"]),
                    "status": "fail",
                    "detail": trf(CliKey::ErrConfigInvalidJson, &[&err.to_string()]),
                    "fix": trf(CliKey::FixRunInstall, &["zcode"]),
                }),
                Ok(cfg) => {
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
                        .filter(|c| !std::path::Path::new(c).is_file())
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
                    "fix": "",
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
            }
        }
        Err(e) => json!({"item": trf(CliKey::ItemAgentIntegration, &["ZCode"]), "status": "warn", "detail": e, "fix": trf(CliKey::FixRunInstall, &["zcode"])}),
    });

    if let Some(home) = paths::home_dir() {
        let cc_settings = home.join(".claude").join("settings.json");
        let cc_cmd_exe = util::read_bounded_string(&cc_settings, MAX_HOST_CONFIG_BYTES)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|cfg| {
                cfg.get("hooks")
                    .and_then(|h| h.as_object())
                    .and_then(|events| {
                        events
                            .values()
                            .filter_map(|v| v.as_array())
                            .flat_map(|arr| arr.iter())
                            .filter_map(|e| e.get("hooks").and_then(|h| h.as_array()))
                            .flatten()
                            .filter_map(|h| h.get("command").and_then(|c| c.as_str()))
                            .find(|c| {
                                c.contains("--managed-by agentbell")
                                    || c.contains("agentbell-cli hook --agent claudecode")
                                    || c.contains("agentbell-cli.exe hook --agent claudecode")
                            })
                            .and_then(registered_program)
                            .map(|p| p.to_string())
                    })
            });
        let cc_ok = cc_cmd_exe
            .as_deref()
            .map(|p| Path::new(p).is_file())
            .unwrap_or(false);
        items.push(json!({
            "item": trf(CliKey::ItemAgentIntegration, &["Claude Code"]),
            "status": if cc_ok {"pass"} else {"warn"},
            "detail": cc_settings.to_string_lossy(),
            "fix": if cc_ok { String::new() } else { trf(CliKey::FixRunInstall, &["claudecode"]) },
        }));

        let qoder_registry = home
            .join(".qoder-cn")
            .join("plugins")
            .join("installed_plugins_v2.json");
        let qoder_settings = home.join(".qoder-cn").join("settings.json");
        let qoder_cli_ok = util::read_bounded_string(&qoder_registry, MAX_HOST_CONFIG_BYTES)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|v| {
                v.get("plugins")
                    .and_then(|p| p.get("agentbell@local"))
                    .and_then(|a| a.as_array())
                    .and_then(|a| a.first())
                    .and_then(|e| e.get("installPath"))
                    .and_then(Value::as_str)
                    .map(|p| Path::new(p).join(paths::cli_exe_name()).is_file())
            })
            .unwrap_or(false);
        let qoder_enabled = util::read_bounded_string(&qoder_settings, MAX_HOST_CONFIG_BYTES)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|v| {
                v.get("enabledPlugins")
                    .and_then(|p| p.get("agentbell@local"))
                    .and_then(Value::as_bool)
            })
            == Some(true);
        let qoder_ok = qoder_cli_ok && qoder_enabled;
        items.push(json!({
            "item": trf(CliKey::ItemAgentIntegration, &["Qoder CN"]),
            "status": if qoder_ok {"pass"} else {"warn"},
            "detail": qoder_registry.to_string_lossy(),
            "fix": if qoder_ok { String::new() } else { trf(CliKey::FixRunInstall, &["qodercn"]) },
        }));

        items.push(workbuddy_health(&home));

        let trae_home = paths::trae_dir().unwrap_or_else(|| home.join(".trae-cn"));
        let trae_hooks = trae_home.join("hooks.json");
        let trae_parsed = util::read_bounded_string(&trae_hooks, MAX_HOST_CONFIG_BYTES)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
        let trae_cmds: Vec<String> = trae_parsed
            .as_ref()
            .and_then(|cfg| cfg.get("hooks").and_then(|h| h.as_object()))
            .map(|events| {
                events
                    .values()
                    .filter_map(|v| v.as_array())
                    .flat_map(|arr| arr.iter())
                    .filter_map(|e| e.get("hooks").and_then(|h| h.as_array()))
                    .flatten()
                    .filter_map(|h| h.get("command").and_then(|c| c.as_str()))
                    .filter(|c| c.contains("--managed-by agentbell"))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let trae_hook_count = trae_cmds.len();
        let trae_cli_ok = !trae_cmds.is_empty()
            && trae_cmds.iter().all(|cmd| {
                let cleaned = cmd.trim().strip_prefix('&').map(str::trim).unwrap_or(cmd);
                let prog = if let Some(rest) = cleaned.strip_prefix('\'') {
                    rest.split('\'').next()
                } else {
                    registered_program(cleaned)
                };
                prog.map(|p| Path::new(p).is_file()).unwrap_or(false)
            });
        let trae_skill = trae_home
            .join("skills")
            .join("agentbell-notify")
            .join("SKILL.md")
            .exists();
        let trae_ok = trae_hook_count >= 3 && trae_skill && trae_cli_ok;
        items.push(json!({
            "item": trf(CliKey::ItemAgentIntegration, &["Trae"]),
            "status": if trae_ok {"pass"} else {"warn"},
            "detail": trf(
                CliKey::TraeDetail,
                &[
                    &trae_hooks.to_string_lossy(),
                    &trae_hook_count.to_string(),
                    if trae_skill { tr(CliKey::WordInstalled) } else { tr(CliKey::WordNotInstalled) },
                ],
            ),
            "fix": if trae_ok { String::new() } else { trf(CliKey::FixRunInstall, &["trae"]) },
        }));

        if cc_ok && trae_ok {
            items.push(json!({
                "item": "Trae + Claude Code",
                "status": "warn",
                "detail": tr(CliKey::DoctorDetailTraeCcBoth),
                "fix": "",
            }));
        }
    }

    items.push(match codex_health::config_path() {
        Ok(config) => codex_health::check(&config),
        Err(error) => json!({"item": trf(CliKey::ItemAgentIntegration, &["Codex"]), "status": "warn", "detail": error}),
    });

    items.push(integrations::dsh_health());

    // 接入安全网（1.3 第 12 条）：接入备份是否存在、能否一键还原。
    items.push(integrations::backup_health());

    let probe = paths::data_dir().join(format!(
        "doctor-{}-{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let writable = paths::ensure_dirs()
        .and_then(|_| {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&probe)?;
            file.write_all(b"ok")
        })
        .is_ok();
    let _ = std::fs::remove_file(&probe);
    items.push(json!({
        "item": tr(CliKey::ItemDataDir),
        "status": if writable {"pass"} else {"fail"},
        "detail": paths::data_dir().to_string_lossy(),
        "fix": "",
    }));

    items.push(check_settings_health(
        &paths::data_dir().join("settings.json"),
    ));
    items.push(check_spool_health(&paths::spool_dir()));
    items.push(check_history_health(
        &paths::history_dir().join("reminders.jsonl"),
    ));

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
                .map(|d| match d {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_default();
            println!("[{mark}] {name}  {detail}");
            // 原始报错只是补充信息，放在结论下一行；通过时这一行也不出现。
            if let Some(error) = item.get("error") {
                let err_str = match error {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                println!("{}", trf(CliKey::DoctorErrorLine, &[&err_str]));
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
}

fn format_duration_lang(secs: u64, lang: Lang) -> String {
    if secs >= 3600 {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        i18n_cli::tf(
            CliKey::DurHoursMins,
            lang,
            &[&h.to_string(), &m.to_string()],
        )
    } else if secs >= 60 {
        let m = secs / 60;
        let s = secs % 60;
        i18n_cli::tf(CliKey::DurMinsSecs, lang, &[&m.to_string(), &s.to_string()])
    } else {
        i18n_cli::tf(CliKey::DurSecs, lang, &[&secs.to_string()])
    }
}

fn should_notify_run(exit_code: i32, elapsed_secs: u64, min_secs: u64, only_on_fail: bool) -> bool {
    if exit_code != 0 {
        return true;
    }
    !only_on_fail && elapsed_secs >= min_secs
}

fn default_run_title(command: &[String]) -> String {
    let raw = command.join(" ");
    util::truncate(&util::clean_text(&raw), 40)
}

struct RunOutcome<'a> {
    exit_code: i32,
    elapsed_secs: u64,
    spawn_error: Option<&'a str>,
}

fn build_run_event(
    agent: &str,
    command: &[String],
    title: Option<&str>,
    cwd: Option<&str>,
    outcome: RunOutcome<'_>,
    lang: Lang,
) -> Event {
    let event_kind = if outcome.exit_code == 0 {
        "completed"
    } else {
        "error"
    };
    let clean_agent = normalize_cli_agent(agent);
    let mut ev = Event::new(&clean_agent, event_kind, "cli-run");
    ev.session_id = Some(format!("adhoc-cli-{}", uuid::Uuid::new_v4().simple()));
    let resolved_title = title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| util::truncate(&util::clean_text(s), 40))
        .unwrap_or_else(|| default_run_title(command));
    ev.title_hint = Some(resolved_title);
    ev.cwd = cwd
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .map(|p| p.to_string_lossy().to_string())
        });
    let dur = format_duration_lang(outcome.elapsed_secs, lang);
    let msg = match outcome.spawn_error {
        Some(err) => i18n_cli::tf(CliKey::RunSpawnFailedMsg, lang, &[err]),
        None if outcome.exit_code == 0 => i18n_cli::tf(CliKey::RunCompletedMsg, lang, &[&dur]),
        None => i18n_cli::tf(
            CliKey::RunFailedMsg,
            lang,
            &[&outcome.exit_code.to_string(), &dur],
        ),
    };
    ev.message = Some(util::truncate(&util::clean_text(&msg), 200));
    ev.pid = Some(std::process::id());
    ev
}

fn run_wrapped_command(
    command: &[String],
    title: Option<&str>,
    agent: &str,
    min_secs: u64,
    only_on_fail: bool,
    cwd: Option<&str>,
) -> i32 {
    if command.is_empty() {
        return 1;
    }
    let started = std::time::Instant::now();
    let mut cmd = std::process::Command::new(&command[0]);
    if command.len() > 1 {
        cmd.args(&command[1..]);
    }
    if let Some(dir) = cwd.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.current_dir(dir);
    }
    cmd.stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit());
    let (code, spawn_err) = match cmd.status() {
        Ok(status) => (status.code().unwrap_or(1), None),
        Err(err) => (127, Some(err.to_string())),
    };
    let elapsed = started.elapsed().as_secs();
    if should_notify_run(code, elapsed, min_secs, only_on_fail) {
        let ev = build_run_event(
            agent,
            command,
            title,
            cwd,
            RunOutcome {
                exit_code: code,
                elapsed_secs: elapsed,
                spawn_error: spawn_err.as_deref(),
            },
            lang(),
        );
        let _ = deliver(ev);
    }
    code
}

struct HistoryCmdArgs<'a> {
    agent: Option<&'a str>,
    project: Option<&'a str>,
    level: Option<u8>,
    keyword: Option<&'a str>,
    days: Option<u32>,
    limit: usize,
    as_json: bool,
    export_csv: Option<&'a Path>,
    export_json: Option<&'a Path>,
    repair: bool,
    yes: bool,
}

fn run_history_cmd(args: &HistoryCmdArgs<'_>) -> i32 {
    let path = paths::history_dir().join("reminders.jsonl");
    let current = lang();
    if args.repair {
        return match agentbell_core::history_stats::repair_history_file(
            &path,
            args.days,
            chrono::Local::now(),
            args.yes,
        ) {
            Ok(plan) => {
                if args.as_json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({
                            "path": path.to_string_lossy(),
                            "exists": plan.exists,
                            "kept_records": plan.kept_records,
                            "corrupt_removed": plan.corrupt_removed,
                            "expired_removed": plan.expired_removed,
                            "empty_removed": plan.empty_removed,
                            "backed_up": plan.backed_up,
                            "applied": args.yes,
                        }))
                        .unwrap_or_default()
                    );
                } else if plan.corrupt_removed == 0
                    && plan.expired_removed == 0
                    && plan.empty_removed == 0
                {
                    println!(
                        "{}",
                        trf(
                            CliKey::HistoryRepairClean,
                            &[&plan.kept_records.to_string()]
                        )
                    );
                } else if args.yes {
                    println!(
                        "{}",
                        trf(
                            CliKey::HistoryRepairDone,
                            &[
                                &plan.kept_records.to_string(),
                                &plan.corrupt_removed.to_string(),
                                &plan.expired_removed.to_string(),
                                &plan.empty_removed.to_string(),
                            ]
                        )
                    );
                } else {
                    println!(
                        "{}",
                        trf(
                            CliKey::HistoryRepairPreview,
                            &[
                                &plan.kept_records.to_string(),
                                &plan.corrupt_removed.to_string(),
                                &plan.expired_removed.to_string(),
                                &plan.empty_removed.to_string(),
                            ]
                        )
                    );
                }
                0
            }
            Err(e) => {
                eprintln!(
                    "{}",
                    trf(
                        CliKey::HistoryRepairFailed,
                        &[&path.to_string_lossy(), &e.to_string()]
                    )
                );
                1
            }
        };
    }
    let records = agentbell_core::history_stats::read_history_records(&path);
    let filtered = agentbell_core::history_stats::filter_records(
        records,
        &agentbell_core::history_stats::HistoryFilter {
            agent: args.agent,
            project: args.project,
            level: args.level,
            keyword: args.keyword,
            days: args.days,
        },
        chrono::Local::now(),
    );
    if let Some(target) = args.export_csv {
        let csv = agentbell_core::history_stats::render_history_csv(&filtered, current);
        return match util::atomic_write(target, csv.as_bytes()) {
            Ok(()) => {
                println!(
                    "{}",
                    trf(
                        CliKey::HistoryExported,
                        &[&filtered.len().to_string(), &target.to_string_lossy()]
                    )
                );
                0
            }
            Err(e) => {
                eprintln!(
                    "{}",
                    trf(
                        CliKey::HistoryExportFailed,
                        &[&target.to_string_lossy(), &e.to_string()]
                    )
                );
                1
            }
        };
    }
    if let Some(target) = args.export_json {
        let raw = serde_json::to_string_pretty(&filtered).unwrap_or_else(|_| "[]".into());
        return match util::atomic_write(target, raw.as_bytes()) {
            Ok(()) => {
                println!(
                    "{}",
                    trf(
                        CliKey::HistoryExported,
                        &[&filtered.len().to_string(), &target.to_string_lossy()]
                    )
                );
                0
            }
            Err(e) => {
                eprintln!(
                    "{}",
                    trf(
                        CliKey::HistoryExportFailed,
                        &[&target.to_string_lossy(), &e.to_string()]
                    )
                );
                1
            }
        };
    }
    let total = filtered.len();
    let cap = args.limit.clamp(1, 200);
    let shown: Vec<_> = filtered.into_iter().take(cap).collect();
    if args.as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "total": total,
                "shown": shown.len(),
                "items": shown,
            }))
            .unwrap_or_default()
        );
        return 0;
    }
    if shown.is_empty() {
        println!("{}", tr(CliKey::HistoryEmpty));
        return 0;
    }
    println!(
        "{}",
        trf(
            CliKey::HistoryHeader,
            &[&shown.len().to_string(), &total.to_string()]
        )
    );
    for item in shown {
        let ts = chrono::DateTime::parse_from_rfc3339(&item.occurred_at)
            .map(|dt| {
                dt.with_timezone(&chrono::Local)
                    .format("%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_else(|_| item.occurred_at.clone());
        let agent_name = agentbell_core::i18n::translate_agent_name(
            current,
            agentbell_core::event::agent_display_name(&item.agent),
        );
        let label = agentbell_core::i18n::event_label_for(&item.event, current);
        println!("[{ts}] [{agent_name} · {label}] {}", item.title);
    }
    0
}

fn format_ascii_bar(count: usize, max: usize, width: usize) -> String {
    if count == 0 || max == 0 {
        return String::new();
    }
    let filled = (count * width).div_ceil(max);
    "#".repeat(filled.clamp(1, width))
}

fn run_stats_cmd(days: u32, as_json: bool) {
    let clamped = days.clamp(1, 90);
    let path = paths::history_dir().join("reminders.jsonl");
    let records = agentbell_core::history_stats::read_history_records(&path);
    let stats = agentbell_core::history_stats::compute_activity_stats(
        &records,
        clamped,
        chrono::Local::now(),
    );
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&stats).unwrap_or_default()
        );
        return;
    }
    if stats.total == 0 {
        println!("{}", trf(CliKey::StatsEmpty, &[&stats.days.to_string()]));
        return;
    }
    let current = lang();
    println!("{}", trf(CliKey::StatsTitle, &[&stats.days.to_string()]));
    println!(
        "{}",
        trf(
            CliKey::StatsTotals,
            &[&stats.total.to_string(), &stats.today.to_string()]
        )
    );
    println!(
        "{}",
        trf(
            CliKey::StatsLevels,
            &[
                &stats.by_level.completed.to_string(),
                &stats.by_level.needs_input.to_string(),
                &stats.by_level.error.to_string(),
                &stats.by_level.other.to_string(),
            ]
        )
    );
    if let Some((hour, count)) = stats.peak_hour {
        println!(
            "{}",
            trf(
                CliKey::StatsPeakHour,
                &[&format!("{hour:02}"), &count.to_string()]
            )
        );
    }
    if !stats.top_agents.is_empty() {
        println!("{}", tr(CliKey::StatsTopAgents));
        for a in &stats.top_agents {
            let name = agentbell_core::i18n::translate_agent_name(
                current,
                agentbell_core::event::agent_display_name(&a.agent),
            );
            println!("  - {name}: {}", a.count);
        }
    }
    if !stats.top_projects.is_empty() {
        println!("{}", tr(CliKey::StatsTopProjects));
        for p in &stats.top_projects {
            println!("  - {}: {}", p.project, p.count);
        }
    }
    println!("{}", tr(CliKey::StatsDailyTitle));
    let max_day = stats.daily.iter().map(|d| d.total).max().unwrap_or(1);
    for day in &stats.daily {
        let bar = format_ascii_bar(day.total, max_day, 16);
        println!("  {} {:>3} {}", day.label, day.total, bar);
    }
}

fn run_digest_cmd(days: u32, agent: Option<&str>, project: Option<&str>, out: Option<&Path>) {
    let path = paths::history_dir().join("reminders.jsonl");
    let records = agentbell_core::history_stats::read_history_records(&path);
    let now = chrono::Local::now();
    let filtered = if agent.is_some() || project.is_some() {
        agentbell_core::history_stats::filter_records(
            records,
            &agentbell_core::history_stats::HistoryFilter {
                agent,
                project,
                level: None,
                keyword: None,
                days: None,
            },
            now,
        )
    } else {
        records
    };
    let md = agentbell_core::history_stats::render_markdown_digest(&filtered, days, now, lang());
    if let Some(target) = out {
        match util::atomic_write(target, md.as_bytes()) {
            Ok(()) => {
                println!(
                    "{}",
                    trf(CliKey::DigestWritten, &[&target.to_string_lossy()])
                );
            }
            Err(e) => {
                eprintln!(
                    "{}",
                    trf(
                        CliKey::DigestWriteFailed,
                        &[&target.to_string_lossy(), &e.to_string()]
                    )
                );
                std::process::exit(1);
            }
        }
    } else {
        print!("{md}");
    }
}

fn wait_status_counts(resp: &Value) -> Option<(u64, u64)> {
    if resp.get("ok").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let pending = resp.get("pending").and_then(Value::as_u64)?;
    let snoozed = resp.get("snoozed").and_then(Value::as_u64).unwrap_or(0);
    Some((pending, snoozed))
}

fn next_wait_sleep(
    timeout_secs: u64,
    elapsed: std::time::Duration,
    interval_secs: u64,
) -> Option<std::time::Duration> {
    let poll = std::time::Duration::from_secs(interval_secs.clamp(1, 60));
    if timeout_secs == 0 {
        return Some(poll);
    }
    let limit = std::time::Duration::from_secs(timeout_secs);
    let remaining = limit.checked_sub(elapsed)?;
    if remaining.is_zero() {
        return None;
    }
    Some(poll.min(remaining))
}

fn run_wait_cmd(timeout: u64, interval: u64) -> i32 {
    let started = std::time::Instant::now();
    let rt = runtime();
    loop {
        let resp = match rt.block_on(ipc::send_command("status", json!({}))) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("{}", trf(CliKey::ErrDaemonUnreachable, &[&e.to_string()]));
                return 1;
            }
        };
        let Some((pending, snoozed)) = wait_status_counts(&resp) else {
            println!(
                "{}",
                serde_json::to_string_pretty(&resp).unwrap_or_default()
            );
            return 1;
        };
        let elapsed = started.elapsed();
        if pending == 0 {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "pending": 0,
                    "snoozed": snoozed,
                    "waited_secs": elapsed.as_secs(),
                }))
                .unwrap_or_default()
            );
            return 0;
        }
        match next_wait_sleep(timeout, elapsed, interval) {
            Some(sleep_for) => std::thread::sleep(sleep_for),
            None => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": false,
                        "timeout": true,
                        "pending": pending,
                        "snoozed": snoozed,
                        "waited_secs": elapsed.as_secs(),
                    }))
                    .unwrap_or_default()
                );
                return 124;
            }
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
struct SpoolEntrySummary {
    file: String,
    size_bytes: u64,
    valid_json: bool,
    quarantined: bool,
    agent: String,
    event: String,
    title: String,
    occurred_at: String,
}

fn is_spool_artifact(p: &Path) -> bool {
    std::fs::symlink_metadata(p)
        .map(|m| m.file_type().is_file())
        .unwrap_or(false)
        && matches!(p.extension().and_then(|e| e.to_str()), Some("json" | "bad"))
}

fn inspect_spool_dir(dir: &Path) -> Vec<SpoolEntrySummary> {
    const MAX_SPOOL_FILE_BYTES: u64 = 256 * 1024;
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_spool_artifact(p))
        .collect();
    files.sort();
    let mut out = Vec::with_capacity(files.len());
    for file_path in files {
        let file = file_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let quarantined = file_path.extension().and_then(|e| e.to_str()) == Some("bad");
        let size_bytes = std::fs::symlink_metadata(&file_path)
            .map(|m| m.len())
            .unwrap_or(0);
        let parsed: Option<Value> = if !quarantined && size_bytes <= MAX_SPOOL_FILE_BYTES {
            util::read_bounded_string(&file_path, MAX_SPOOL_FILE_BYTES)
                .ok()
                .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
                .filter(Value::is_object)
        } else {
            None
        };
        let (valid_json, agent, event, title, occurred_at) = match parsed {
            Some(v) => (
                true,
                v.get("agent")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                v.get("event")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                v.get("title_hint")
                    .or_else(|| v.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                v.get("occurred_at")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            ),
            None => (
                false,
                String::new(),
                String::new(),
                String::new(),
                String::new(),
            ),
        };
        out.push(SpoolEntrySummary {
            file,
            size_bytes,
            valid_json,
            quarantined,
            agent,
            event,
            title,
            occurred_at,
        });
    }
    out
}

fn clear_spool_dir(dir: &Path) -> (usize, Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return (0, Vec::new());
    };
    let mut removed = 0usize;
    let mut errors = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if is_spool_artifact(&p) {
            match std::fs::remove_file(&p) {
                Ok(()) => removed += 1,
                Err(e) => errors.push(format!("{}: {e}", p.display())),
            }
        }
    }
    (removed, errors)
}

fn run_spool_cmd(clear: bool, yes: bool, as_json: bool) -> i32 {
    let dir = paths::spool_dir();
    let entries = inspect_spool_dir(&dir);
    if clear {
        if !yes {
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "dry_run": true,
                        "dir": dir.to_string_lossy(),
                        "count": entries.len(),
                        "items": entries,
                    }))
                    .unwrap_or_default()
                );
            } else {
                println!(
                    "{}",
                    trf(CliKey::SpoolClearNeedYes, &[&entries.len().to_string()])
                );
            }
            return 0;
        }
        let (removed, errors) = clear_spool_dir(&dir);
        if as_json {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "ok": errors.is_empty(),
                    "dir": dir.to_string_lossy(),
                    "removed": removed,
                    "errors": errors,
                }))
                .unwrap_or_default()
            );
        } else {
            println!("{}", trf(CliKey::SpoolCleared, &[&removed.to_string()]));
            for err in &errors {
                eprintln!("{err}");
            }
        }
        return if errors.is_empty() { 0 } else { 1 };
    }
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "dir": dir.to_string_lossy(),
                "count": entries.len(),
                "items": entries,
            }))
            .unwrap_or_default()
        );
        return 0;
    }
    if entries.is_empty() {
        println!("{}", tr(CliKey::SpoolEmpty));
        return 0;
    }
    println!(
        "{}",
        trf(
            CliKey::SpoolHeader,
            &[&dir.to_string_lossy(), &entries.len().to_string()]
        )
    );
    for item in entries {
        let label = if item.title.is_empty() {
            item.event.clone()
        } else {
            item.title.clone()
        };
        println!(
            "  - {} ({} B) [{} · {}] {}",
            item.file, item.size_bytes, item.agent, item.occurred_at, label
        );
    }
    0
}

fn read_tail_lines_filtered(
    path: &Path,
    max_lines: usize,
    max_bytes: u64,
    grep: Option<&str>,
) -> std::io::Result<(usize, Vec<String>)> {
    use std::io::{Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "log path is not a regular file",
        ));
    }
    let len = meta.len();
    let cap = max_bytes.max(1);
    let truncated = len > cap;
    if truncated {
        file.seek(SeekFrom::Start(len - cap))?;
    }
    let mut buf = Vec::new();
    file.take(cap).read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    if truncated && !lines.is_empty() {
        lines.remove(0);
    }
    if let Some(needle) = grep.map(str::trim).filter(|s| !s.is_empty()) {
        let low = needle.to_lowercase();
        lines.retain(|line| line.to_lowercase().contains(&low));
    }
    let total_matched = lines.len();
    let keep = max_lines.clamp(1, 500);
    if lines.len() > keep {
        let start = lines.len() - keep;
        lines = lines.split_off(start);
    }
    Ok((total_matched, lines))
}

#[cfg(test)]
fn read_tail_lines(path: &Path, max_lines: usize, max_bytes: u64) -> std::io::Result<Vec<String>> {
    read_tail_lines_filtered(path, max_lines, max_bytes, None).map(|(_, rows)| rows)
}

fn format_status_short(status: &Value, current: Lang) -> String {
    let pending = status.get("pending").and_then(Value::as_u64).unwrap_or(0);
    let mut parts = vec![i18n_cli::tf(
        CliKey::StatusShortPending,
        current,
        &[&pending.to_string()],
    )];
    let snoozed = status.get("snoozed").and_then(Value::as_u64).unwrap_or(0);
    if snoozed > 0 {
        parts.push(i18n_cli::tf(
            CliKey::StatusShortSnoozed,
            current,
            &[&snoozed.to_string()],
        ));
    }
    if status.get("paused").and_then(Value::as_bool) == Some(true) {
        parts.push(i18n_cli::t(CliKey::StatusShortPaused, current).to_string());
    }
    let mute_secs = status
        .get("mute_remaining_secs")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if mute_secs > 0 {
        let mins = mute_secs.div_ceil(60).max(1);
        parts.push(i18n_cli::tf(
            CliKey::StatusShortMuted,
            current,
            &[&mins.to_string()],
        ));
    }
    let meeting_secs = status
        .get("meeting_remaining_secs")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if status.get("meeting").and_then(Value::as_bool) == Some(true) && meeting_secs > 0 {
        let mins = meeting_secs.div_ceil(60).max(1);
        parts.push(i18n_cli::tf(
            CliKey::StatusShortMeeting,
            current,
            &[&mins.to_string()],
        ));
    }
    if status.get("dnd_active").and_then(Value::as_bool) == Some(true) {
        parts.push(i18n_cli::t(CliKey::StatusShortDnd, current).to_string());
    }
    if status.get("quiet_active").and_then(Value::as_bool) == Some(true) {
        parts.push(i18n_cli::t(CliKey::StatusShortQuiet, current).to_string());
    }
    format!("AgentBell: {}", parts.join(" · "))
}

fn inspect_log_files(dir: &Path) -> Vec<(PathBuf, u64)> {
    let mut found = Vec::new();
    for name in ["gui.log", "gui.log.1"] {
        let p = dir.join(name);
        if let Ok(meta) = std::fs::symlink_metadata(&p) {
            if meta.file_type().is_file() {
                found.push((p, meta.len()));
            }
        }
    }
    found
}

fn clear_log_files(dir: &Path) -> (usize, u64, Vec<String>) {
    let mut removed = 0usize;
    let mut freed = 0u64;
    let mut errors = Vec::new();
    for (p, size) in inspect_log_files(dir) {
        match std::fs::remove_file(&p) {
            Ok(()) => {
                removed += 1;
                freed = freed.saturating_add(size);
            }
            Err(e) => errors.push(format!("{}: {e}", p.display())),
        }
    }
    (removed, freed, errors)
}

fn run_logs_cmd(
    lines: usize,
    only_path: bool,
    grep: Option<&str>,
    as_json: bool,
    clear: bool,
    yes: bool,
) -> i32 {
    let logs_dir = paths::logs_dir();
    let path = logs_dir.join("gui.log");
    if clear {
        if !yes {
            let files = inspect_log_files(&logs_dir);
            let total_bytes: u64 = files.iter().map(|(_, s)| *s).sum();
            let file_names: Vec<String> = files
                .iter()
                .filter_map(|(p, _)| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .collect();
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "dry_run": true,
                        "dir": logs_dir.to_string_lossy(),
                        "files": file_names,
                        "total_bytes": total_bytes,
                    }))
                    .unwrap_or_default()
                );
            } else if files.is_empty() {
                println!("{}", tr(CliKey::LogsClearEmpty));
            } else {
                println!(
                    "{}",
                    trf(
                        CliKey::LogsClearPreview,
                        &[&files.len().to_string(), &total_bytes.to_string()]
                    )
                );
            }
            return 0;
        }
        let (removed, freed, errors) = clear_log_files(&logs_dir);
        if as_json {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "ok": errors.is_empty(),
                    "dir": logs_dir.to_string_lossy(),
                    "removed_files": removed,
                    "freed_bytes": freed,
                    "errors": errors,
                }))
                .unwrap_or_default()
            );
        } else {
            println!(
                "{}",
                trf(
                    CliKey::LogsCleared,
                    &[&removed.to_string(), &freed.to_string()]
                )
            );
            for err in &errors {
                eprintln!("{err}");
            }
        }
        return if errors.is_empty() { 0 } else { 1 };
    }
    if only_path {
        if as_json {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({ "path": path.to_string_lossy() }))
                    .unwrap_or_default()
            );
        } else {
            println!("{}", path.to_string_lossy());
        }
        return 0;
    }
    if !path.exists() {
        if as_json {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "path": path.to_string_lossy(),
                    "exists": false,
                    "total_matched": 0,
                    "shown": 0,
                    "lines": [],
                }))
                .unwrap_or_default()
            );
        } else {
            println!("{}", trf(CliKey::LogsMissing, &[&path.to_string_lossy()]));
        }
        return 0;
    }
    match read_tail_lines_filtered(&path, lines, 512 * 1024, grep) {
        Ok((total_matched, rows)) if as_json => {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "path": path.to_string_lossy(),
                    "exists": true,
                    "total_matched": total_matched,
                    "shown": rows.len(),
                    "lines": rows,
                }))
                .unwrap_or_default()
            );
            0
        }
        Ok((_, rows)) if rows.is_empty() => {
            if let Some(needle) = grep.map(str::trim).filter(|s| !s.is_empty()) {
                println!("{}", trf(CliKey::LogsNoMatch, &[needle]));
            } else {
                println!("{}", trf(CliKey::LogsEmpty, &[&path.to_string_lossy()]));
            }
            0
        }
        Ok((_, rows)) => {
            for row in rows {
                println!("{row}");
            }
            0
        }
        Err(e) => {
            eprintln!("{}", trf(CliKey::ErrReadFailed, &[&e.to_string()]));
            1
        }
    }
}

fn load_settings_json_value(path: &Path) -> Result<(bool, Value), String> {
    const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;
    let buf = match util::read_bounded_bytes(path, MAX_SETTINGS_BYTES) {
        Ok(buf) => buf,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((false, json!({}))),
        Err(e) => return Err(e.to_string()),
    };
    let raw = String::from_utf8(buf).map_err(|e| e.to_string())?;
    let val: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    Ok((true, val))
}

fn check_settings_health(settings_file: &Path) -> Value {
    match load_settings_json_value(settings_file) {
        Ok((false, _)) => json!({
            "item": tr(CliKey::ItemSettingsFile),
            "status": "pass",
            "detail": tr(CliKey::DoctorSettingsDefault),
            "fix": "",
        }),
        Ok((true, Value::Object(_))) => json!({
            "item": tr(CliKey::ItemSettingsFile),
            "status": "pass",
            "detail": trf(CliKey::DoctorSettingsValid, &[&settings_file.to_string_lossy()]),
            "fix": "",
        }),
        Ok((true, _)) => json!({
            "item": tr(CliKey::ItemSettingsFile),
            "status": "warn",
            "detail": trf(CliKey::DoctorSettingsInvalid, &[&settings_file.to_string_lossy(), "not a JSON object"]),
            "fix": tr(CliKey::FixSettingsInvalid),
        }),
        Err(e) => json!({
            "item": tr(CliKey::ItemSettingsFile),
            "status": "warn",
            "detail": trf(CliKey::DoctorSettingsInvalid, &[&settings_file.to_string_lossy(), &e]),
            "fix": tr(CliKey::FixSettingsInvalid),
        }),
    }
}

fn check_spool_health(dir: &Path) -> Value {
    let entries = inspect_spool_dir(dir);
    if entries.is_empty() {
        return json!({
            "item": tr(CliKey::ItemSpoolQueue),
            "status": "pass",
            "detail": tr(CliKey::DoctorSpoolClean),
            "fix": "",
        });
    }
    let invalid = entries.iter().filter(|e| !e.valid_json).count();
    json!({
        "item": tr(CliKey::ItemSpoolQueue),
        "status": "warn",
        "detail": trf(CliKey::DoctorSpoolBacklog, &[&entries.len().to_string(), &invalid.to_string()]),
        "fix": tr(CliKey::FixSpoolBacklog),
    })
}

fn check_history_health(history_file: &Path) -> Value {
    let res = agentbell_core::history_stats::inspect_history_integrity(history_file);
    if !res.exists {
        return json!({
            "item": tr(CliKey::ItemHistoryIntegrity),
            "status": "pass",
            "detail": tr(CliKey::DoctorHistoryEmpty),
            "fix": "",
        });
    }
    if res.invalid_lines == 0 {
        return json!({
            "item": tr(CliKey::ItemHistoryIntegrity),
            "status": "pass",
            "detail": trf(CliKey::DoctorHistoryClean, &[&res.valid_records.to_string()]),
            "fix": "",
        });
    }
    json!({
        "item": tr(CliKey::ItemHistoryIntegrity),
        "status": "warn",
        "detail": trf(CliKey::DoctorHistoryCorrupt, &[&res.valid_records.to_string(), &res.invalid_lines.to_string()]),
        "fix": tr(CliKey::FixHistoryCorrupt),
    })
}

fn validate_settings_import_json(path: &Path) -> Result<(Value, usize), String> {
    let (exists, val) = load_settings_json_value(path)?;
    if !exists {
        return Err(trf(CliKey::ErrNotFoundAt, &[&path.to_string_lossy()]));
    }
    let key_count = match val.as_object() {
        Some(map) => map.len(),
        None => return Err(tr(CliKey::ErrTopLevelNotObject).to_string()),
    };
    Ok((val, key_count))
}

fn import_settings_file(src: &Path, dst: &Path, apply: bool) -> Result<(usize, bool), String> {
    let (val, key_count) = validate_settings_import_json(src)?;
    if !apply {
        return Ok((key_count, false));
    }
    let mut backed_up = false;
    const MAX_BACKUP_SETTINGS_BYTES: u64 = 4 * 1024 * 1024;
    match util::read_bounded_bytes(dst, MAX_BACKUP_SETTINGS_BYTES) {
        Ok(prev) => {
            let bak = dst.with_extension("json.bak");
            util::atomic_write(&bak, &prev).map_err(|e| e.to_string())?;
            backed_up = true;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    let pretty = serde_json::to_string_pretty(&val).map_err(|e| e.to_string())?;
    util::atomic_write(dst, pretty.as_bytes()).map_err(|e| e.to_string())?;
    Ok((key_count, backed_up))
}

fn run_config_cmd(as_json: bool, export: Option<&Path>, import: Option<&Path>, yes: bool) -> i32 {
    let data_dir = paths::data_dir();
    let install_dir = paths::install_dir();
    let settings_file = data_dir.join("settings.json");
    if let Some(src) = import {
        return match import_settings_file(src, &settings_file, yes) {
            Ok((keys, _)) if !yes => {
                if as_json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({
                            "ok": true,
                            "dry_run": true,
                            "keys": keys,
                            "source": src.to_string_lossy(),
                            "target": settings_file.to_string_lossy(),
                        }))
                        .unwrap_or_default()
                    );
                } else {
                    println!(
                        "{}",
                        trf(
                            CliKey::ConfigImportPreview,
                            &[&keys.to_string(), &settings_file.to_string_lossy()]
                        )
                    );
                }
                0
            }
            Ok((keys, backed_up)) => {
                if as_json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({
                            "ok": true,
                            "keys": keys,
                            "backed_up": backed_up,
                            "target": settings_file.to_string_lossy(),
                        }))
                        .unwrap_or_default()
                    );
                } else {
                    println!(
                        "{}",
                        trf(
                            CliKey::ConfigImportDone,
                            &[&keys.to_string(), &settings_file.to_string_lossy()]
                        )
                    );
                }
                0
            }
            Err(e) => {
                eprintln!(
                    "{}",
                    trf(CliKey::ConfigImportFailed, &[&src.to_string_lossy(), &e])
                );
                1
            }
        };
    }
    let (exists, settings) = match load_settings_json_value(&settings_file) {
        Ok(res) => res,
        Err(e) => {
            eprintln!(
                "{}",
                trf(
                    CliKey::ConfigReadFailed,
                    &[&settings_file.to_string_lossy(), &e]
                )
            );
            return 1;
        }
    };
    if let Some(target) = export {
        let pretty = serde_json::to_string_pretty(&settings).unwrap_or_else(|_| "{}".into());
        match util::atomic_write(target, pretty.as_bytes()) {
            Ok(()) => {
                println!(
                    "{}",
                    trf(CliKey::ConfigExported, &[&target.to_string_lossy()])
                );
                return 0;
            }
            Err(e) => {
                eprintln!(
                    "{}",
                    trf(
                        CliKey::ConfigExportFailed,
                        &[&target.to_string_lossy(), &e.to_string()]
                    )
                );
                return 1;
            }
        }
    }
    let lang_code = lang().code();
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "effective_language": lang_code,
                "data_dir": data_dir.to_string_lossy(),
                "install_dir": install_dir.to_string_lossy(),
                "settings_file": settings_file.to_string_lossy(),
                "exists": exists,
                "settings": settings,
            }))
            .unwrap_or_default()
        );
        return 0;
    }
    println!("{}", tr(CliKey::ConfigTitle));
    println!("  {}", trf(CliKey::ConfigFieldLang, &[lang_code]));
    println!(
        "  {}",
        trf(CliKey::ConfigFieldDataDir, &[&data_dir.to_string_lossy()])
    );
    println!(
        "  {}",
        trf(
            CliKey::ConfigFieldInstallDir,
            &[&install_dir.to_string_lossy()]
        )
    );
    println!(
        "  {}",
        trf(
            CliKey::ConfigFieldSettingsFile,
            &[&settings_file.to_string_lossy()]
        )
    );
    println!(
        "{}",
        serde_json::to_string_pretty(&settings).unwrap_or_default()
    );
    0
}

#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
struct BackupEntrySummary {
    agent: String,
    file: String,
    size_bytes: u64,
    modified_at: String,
}

fn inspect_backups_dir(dir: &Path) -> Vec<BackupEntrySummary> {
    let mut items = Vec::new();
    let Ok(agents) = std::fs::read_dir(dir) else {
        return items;
    };
    for agent_entry in agents.flatten() {
        let Ok(agent_ft) = agent_entry.file_type() else {
            continue;
        };
        if !agent_ft.is_dir() {
            continue;
        }
        let agent = agent_entry.file_name().to_string_lossy().into_owned();
        let Ok(files) = std::fs::read_dir(agent_entry.path()) else {
            continue;
        };
        for file_entry in files.flatten() {
            let Ok(file_ft) = file_entry.file_type() else {
                continue;
            };
            if !file_ft.is_file() {
                continue;
            }
            let Ok(meta) = file_entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let file = file_entry.file_name().to_string_lossy().into_owned();
            let modified_at = meta
                .modified()
                .ok()
                .map(|t| {
                    chrono::DateTime::<chrono::Local>::from(t)
                        .to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
                })
                .unwrap_or_default();
            items.push(BackupEntrySummary {
                agent: agent.clone(),
                file,
                size_bytes: meta.len(),
                modified_at,
            });
        }
    }
    items.sort_by(|a, b| a.agent.cmp(&b.agent).then_with(|| a.file.cmp(&b.file)));
    items
}

fn run_backups_cmd(as_json: bool) -> i32 {
    let root = paths::backups_dir();
    let items = inspect_backups_dir(&root);
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "dir": root.to_string_lossy(),
                "count": items.len(),
                "items": items,
            }))
            .unwrap_or_default()
        );
        return 0;
    }
    if items.is_empty() {
        println!("{}", tr(CliKey::BackupsEmpty));
        return 0;
    }
    println!(
        "{}",
        trf(
            CliKey::BackupsHeader,
            &[&items.len().to_string(), &root.to_string_lossy()]
        )
    );
    for item in items {
        println!(
            "  [{}] {} ({} B) {}",
            item.agent, item.file, item.size_bytes, item.modified_at
        );
    }
    0
}

#[cfg(test)]
mod extra_cmd_tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn cli_parses_new_subcommands_and_ergonomic_mute_meeting() {
        let m1 = Cli::try_parse_from(["agentbell-cli", "mute", "45"]).unwrap();
        assert!(matches!(
            m1.cmd,
            Cmd::Mute {
                minutes_pos: Some(45),
                minutes: None
            }
        ));
        let m2 = Cli::try_parse_from(["agentbell-cli", "mute", "--minutes", "15"]).unwrap();
        assert!(matches!(
            m2.cmd,
            Cmd::Mute {
                minutes_pos: None,
                minutes: Some(15)
            }
        ));
        assert!(Cli::try_parse_from(["agentbell-cli", "mute", "15", "--minutes", "20"]).is_err());

        let mt1 = Cli::try_parse_from(["agentbell-cli", "meeting", "30"]).unwrap();
        assert!(matches!(
            mt1.cmd,
            Cmd::Meeting {
                minutes_pos: Some(30),
                minutes: None
            }
        ));
        let mt2 = Cli::try_parse_from(["agentbell-cli", "meeting", "--minutes", "0"]).unwrap();
        assert!(matches!(
            mt2.cmd,
            Cmd::Meeting {
                minutes_pos: None,
                minutes: Some(0)
            }
        ));
        assert!(Cli::try_parse_from(["agentbell-cli", "pause"]).is_ok());
        assert!(Cli::try_parse_from(["agentbell-cli", "resume"]).is_ok());
        assert!(Cli::try_parse_from(["agentbell-cli", "test"]).is_ok());
        assert!(Cli::try_parse_from(["agentbell-cli", "show"]).is_ok());
        assert!(Cli::try_parse_from(["agentbell-cli", "history", "--days", "3", "--json"]).is_ok());
        assert!(Cli::try_parse_from(["agentbell-cli", "stats", "--days", "14"]).is_ok());

        let run = Cli::try_parse_from([
            "agentbell-cli",
            "run",
            "--min-secs",
            "10",
            "--only-on-fail",
            "--",
            "cargo",
            "test",
            "--locked",
        ])
        .unwrap();
        match run.cmd {
            Cmd::Run {
                min_secs,
                only_on_fail,
                command,
                ..
            } => {
                assert_eq!(min_secs, 10);
                assert!(only_on_fail);
                assert_eq!(command, vec!["cargo", "test", "--locked"]);
            }
            _ => panic!("expected Cmd::Run"),
        }
    }

    #[test]
    fn run_helpers_format_and_filter_properly() {
        assert!(!should_notify_run(0, 5, 10, false));
        assert!(should_notify_run(0, 10, 10, false));
        assert!(!should_notify_run(0, 99, 10, true));
        assert!(should_notify_run(2, 0, 999, true));
        assert_eq!(format_duration_lang(45, Lang::En), "45s");
        assert_eq!(format_duration_lang(125, Lang::En), "2m 5s");
        assert_eq!(format_duration_lang(3720, Lang::En), "1h 2m");

        let ev = build_run_event(
            "generic",
            &["cargo".into(), "build".into()],
            None,
            Some(r"E:\work\demo"),
            RunOutcome {
                exit_code: 3,
                elapsed_secs: 12,
                spawn_error: None,
            },
            Lang::En,
        );
        assert_eq!(ev.event, "error");
        assert_eq!(ev.title_hint.as_deref(), Some("cargo build"));
        assert!(ev.message.as_deref().unwrap().contains("3"));
        assert_eq!(format_ascii_bar(0, 10, 16), "");
        assert_eq!(format_ascii_bar(5, 10, 16).len(), 8);
    }

    #[test]
    fn cli_parses_snooze_digest_wait_and_eval_helper() {
        let s0 = Cli::try_parse_from(["agentbell-cli", "snooze"]).unwrap();
        assert!(matches!(
            s0.cmd,
            Cmd::Snooze {
                minutes_pos: None,
                minutes: None,
                id: None
            }
        ));
        let s1 = Cli::try_parse_from(["agentbell-cli", "snooze", "10"]).unwrap();
        assert!(matches!(
            s1.cmd,
            Cmd::Snooze {
                minutes_pos: Some(10),
                minutes: None,
                id: None
            }
        ));
        let s2 = Cli::try_parse_from(["agentbell-cli", "snooze", "--minutes", "15", "--id", "abc"])
            .unwrap();
        assert!(matches!(
            s2.cmd,
            Cmd::Snooze {
                minutes_pos: None,
                minutes: Some(15),
                id: Some(ref target)
            } if target == "abc"
        ));
        assert!(Cli::try_parse_from(["agentbell-cli", "snooze", "5", "--minutes", "10"]).is_err());

        let d = Cli::try_parse_from([
            "agentbell-cli",
            "digest",
            "--days",
            "14",
            "--agent",
            "codex",
            "--project",
            "demo",
            "--out",
            "out.md",
        ])
        .unwrap();
        match d.cmd {
            Cmd::Digest {
                days,
                agent,
                project,
                out,
            } => {
                assert_eq!(days, 14);
                assert_eq!(agent.as_deref(), Some("codex"));
                assert_eq!(project.as_deref(), Some("demo"));
                assert_eq!(out, Some(PathBuf::from("out.md")));
            }
            _ => panic!("expected Cmd::Digest"),
        }

        let w = Cli::try_parse_from([
            "agentbell-cli",
            "wait",
            "--timeout",
            "60",
            "--interval",
            "5",
        ])
        .unwrap();
        assert!(matches!(
            w.cmd,
            Cmd::Wait {
                timeout: 60,
                interval: 5
            }
        ));

        assert_eq!(
            wait_status_counts(&json!({"ok": true, "pending": 0, "snoozed": 2})),
            Some((0, 2))
        );
        assert_eq!(
            wait_status_counts(&json!({"ok": true, "pending": 3})),
            Some((3, 0))
        );
        assert_eq!(
            wait_status_counts(&json!({"ok": false, "pending": 0})),
            None
        );
        assert_eq!(wait_status_counts(&json!({"ok": true})), None);
    }

    #[test]
    fn cli_parses_wake_spool_logs_config_and_helpers_work() {
        assert!(Cli::try_parse_from(["agentbell-cli", "wake"]).is_ok());
        assert!(Cli::try_parse_from(["agentbell-cli", "wake", "--id", "r1"]).is_ok());
        assert!(
            Cli::try_parse_from(["agentbell-cli", "spool", "--clear", "--yes", "--json"]).is_ok()
        );
        assert!(Cli::try_parse_from(["agentbell-cli", "logs", "--lines", "10", "--path"]).is_ok());
        assert!(
            Cli::try_parse_from(["agentbell-cli", "config", "--json", "--export", "c.json"])
                .is_ok()
        );

        let dir = std::env::temp_dir().join(format!("agentbell-cli-ops-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let spool = dir.join("spool");
        std::fs::create_dir_all(&spool).unwrap();
        std::fs::write(
            spool.join("a.json"),
            r#"{"agent":"codex","event":"completed","title_hint":"done","occurred_at":"2026-12-19T12:00:00+08:00"}"#,
        )
        .unwrap();
        std::fs::write(spool.join("b.json"), "{bad").unwrap();
        std::fs::write(spool.join("ignore.txt"), "keep").unwrap();
        let items = inspect_spool_dir(&spool);
        assert_eq!(items.len(), 2);
        assert!(items[0].valid_json && items[0].agent == "codex");
        assert!(!items[1].valid_json);
        let (removed, errs) = clear_spool_dir(&spool);
        assert_eq!(removed, 2);
        assert!(errs.is_empty());
        assert!(spool.join("ignore.txt").exists());

        let log_file = dir.join("gui.log");
        let lines: Vec<String> = (1..=30).map(|i| format!("line-{i:02}")).collect();
        std::fs::write(&log_file, lines.join("\n")).unwrap();
        assert_eq!(
            read_tail_lines(&log_file, 3, 1024).unwrap(),
            vec!["line-28", "line-29", "line-30"]
        );
        let tailed = read_tail_lines(&log_file, 5, 28).unwrap();
        assert!(!tailed.is_empty() && tailed.last().unwrap() == "line-30");
        assert!(!tailed[0].starts_with("e-"));

        assert_eq!(
            load_settings_json_value(&dir.join("missing.json")).unwrap(),
            (false, json!({}))
        );
        let cfg = dir.join("settings.json");
        std::fs::write(&cfg, r#"{"voice":false}"#).unwrap();
        let (exists, val) = load_settings_json_value(&cfg).unwrap();
        assert!(exists && val["voice"] == false);
        let bad_cfg = dir.join("bad.json");
        std::fs::write(&bad_cfg, "{not-json").unwrap();
        assert!(load_settings_json_value(&bad_cfg).is_err());

        assert!(Cli::try_parse_from(["agentbell-cli", "history", "--export-csv", "a.csv"]).is_ok());
        assert!(
            Cli::try_parse_from(["agentbell-cli", "history", "--export-json", "a.json"]).is_ok()
        );
        assert!(Cli::try_parse_from([
            "agentbell-cli",
            "history",
            "--export-csv",
            "a.csv",
            "--export-json",
            "a.json"
        ])
        .is_err());
        assert!(
            Cli::try_parse_from(["agentbell-cli", "config", "--import", "in.json", "--yes"])
                .is_ok()
        );
        assert!(Cli::try_parse_from([
            "agentbell-cli",
            "config",
            "--export",
            "a.json",
            "--import",
            "b.json"
        ])
        .is_err());

        let imp_src = dir.join("imp.json");
        let imp_dst = dir.join("dst.json");
        std::fs::write(&imp_src, r#"{"voice":true,"sound":false}"#).unwrap();
        std::fs::write(&imp_dst, r#"{"voice":false}"#).unwrap();
        assert_eq!(
            import_settings_file(&imp_src, &imp_dst, false).unwrap(),
            (2, false)
        );
        assert!(std::fs::read_to_string(&imp_dst).unwrap().contains("false"));
        assert_eq!(
            import_settings_file(&imp_src, &imp_dst, true).unwrap(),
            (2, true)
        );
        assert!(imp_dst.with_extension("json.bak").exists());
        assert!(std::fs::read_to_string(&imp_dst).unwrap().contains("true"));
        let arr_cfg = dir.join("arr.json");
        std::fs::write(&arr_cfg, "[1,2]").unwrap();
        assert!(import_settings_file(&arr_cfg, &imp_dst, false).is_err());

        assert_eq!(
            check_settings_health(&dir.join("none.json"))["status"],
            "pass"
        );
        assert_eq!(check_settings_health(&imp_dst)["status"], "pass");
        assert_eq!(check_settings_health(&arr_cfg)["status"], "warn");
        assert_eq!(check_spool_health(&spool)["status"], "pass");
        std::fs::write(spool.join("pending.json"), "{bad").unwrap();
        assert_eq!(check_spool_health(&spool)["status"], "warn");
        let hist_ok = dir.join("hist-ok.jsonl");
        std::fs::write(
            &hist_ok,
            r#"{"id":"1","agent":"codex","event":"completed"}"#,
        )
        .unwrap();
        assert_eq!(
            check_history_health(&dir.join("hist-none.jsonl"))["status"],
            "pass"
        );
        assert_eq!(check_history_health(&hist_ok)["status"], "pass");
        let hist_bad = dir.join("hist-bad.jsonl");
        std::fs::write(&hist_bad, "{bad\n").unwrap();
        assert_eq!(check_history_health(&hist_bad)["status"], "warn");

        assert!(Cli::try_parse_from([
            "agentbell-cli",
            "history",
            "--repair",
            "--yes",
            "--days",
            "30"
        ])
        .is_ok());
        assert!(Cli::try_parse_from([
            "agentbell-cli",
            "history",
            "--repair",
            "--export-csv",
            "a.csv"
        ])
        .is_err());
        assert!(Cli::try_parse_from([
            "agentbell-cli",
            "history",
            "--repair",
            "--export-json",
            "a.json"
        ])
        .is_err());
        assert!(Cli::try_parse_from(["agentbell-cli", "backups", "--json"]).is_ok());

        let backups_root = dir.join("backups");
        assert!(inspect_backups_dir(&backups_root).is_empty());
        let cc_dir = backups_root.join("claudecode");
        let wb_dir = backups_root.join("workbuddy");
        std::fs::create_dir_all(&cc_dir).unwrap();
        std::fs::create_dir_all(&wb_dir).unwrap();
        std::fs::write(backups_root.join("top.txt"), "skip").unwrap();
        std::fs::write(cc_dir.join("manifest.json"), "{}").unwrap();
        std::fs::write(cc_dir.join("a.bak"), "123").unwrap();
        std::fs::write(wb_dir.join("settings.json"), "abcd").unwrap();
        let listed = inspect_backups_dir(&backups_root);
        assert_eq!(listed.len(), 3);
        assert_eq!(listed[0].agent, "claudecode");
        assert_eq!(listed[0].file, "a.bak");
        assert_eq!(listed[0].size_bytes, 3);
        assert_eq!(listed[1].file, "manifest.json");
        assert_eq!(listed[2].agent, "workbuddy");
        assert_eq!(listed[2].size_bytes, 4);

        assert!(Cli::try_parse_from([
            "agentbell-cli",
            "logs",
            "--grep",
            "err",
            "--json",
            "--lines",
            "15"
        ])
        .is_ok());
        let grep_log = dir.join("grep.log");
        std::fs::write(
            &grep_log,
            "INFO start\nERROR one\ninfo middle\nerror TWO\nWARN end\nerror THREE\n",
        )
        .unwrap();
        let (total, matched) = read_tail_lines_filtered(&grep_log, 2, 4096, Some("ERROR")).unwrap();
        assert_eq!(total, 3);
        assert_eq!(matched, vec!["error TWO", "error THREE"]);
        let (none_total, none_rows) =
            read_tail_lines_filtered(&grep_log, 10, 4096, Some("zzz-missing")).unwrap();
        assert_eq!(none_total, 0);
        assert!(none_rows.is_empty());

        assert!(Cli::try_parse_from(["agentbell-cli", "status", "--short"]).is_ok());
        assert!(
            Cli::try_parse_from(["agentbell-cli", "logs", "--clear", "--yes", "--json"]).is_ok()
        );
        assert!(
            Cli::try_parse_from(["agentbell-cli", "logs", "--clear", "--grep", "err"]).is_err()
        );
        assert!(Cli::try_parse_from(["agentbell-cli", "logs", "--clear", "--path"]).is_err());

        for lang in Lang::all() {
            let idle = format_status_short(&json!({"pending": 0}), lang);
            assert!(idle.starts_with("AgentBell: "), "{idle}");
            let busy = format_status_short(
                &json!({
                    "pending": 2,
                    "snoozed": 1,
                    "paused": true,
                    "mute_remaining_secs": 125,
                    "meeting": true,
                    "meeting_remaining_secs": 600,
                    "dnd_active": true,
                    "quiet_active": true,
                }),
                lang,
            );
            assert!(
                busy.contains("2") && busy.contains("3") && busy.contains("10"),
                "{busy}"
            );
            assert!(busy.matches(" · ").count() >= 6, "{busy}");
        }

        let log_dir = dir.join("logs_clean");
        std::fs::create_dir_all(&log_dir).unwrap();
        std::fs::write(log_dir.join("gui.log"), "12345").unwrap();
        std::fs::write(log_dir.join("gui.log.1"), "abcdef").unwrap();
        std::fs::write(log_dir.join("keep.txt"), "stay").unwrap();
        let found = inspect_log_files(&log_dir);
        assert_eq!(found.len(), 2);
        let (removed, freed, errs) = clear_log_files(&log_dir);
        assert_eq!(removed, 2);
        assert_eq!(freed, 11);
        assert!(errs.is_empty());
        assert!(log_dir.join("keep.txt").exists());
        assert!(inspect_log_files(&log_dir).is_empty());

        let now_unix = 1_800_000_000;
        let snap = usage::QuotaSnapshot {
            agent: "codex",
            observed_at: "2026-12-19T12:00:00+00:00".into(),
            windows: vec![
                usage::QuotaWindow {
                    label: "5h",
                    window_minutes: 300,
                    used_percent: 75.0,
                    resets_at: now_unix + 3600,
                },
                usage::QuotaWindow {
                    label: "7d",
                    window_minutes: 10080,
                    used_percent: 93.0,
                    resets_at: now_unix - 10,
                },
            ],
        };
        let usage_val = usage_snapshot_json(&snap, now_unix);
        assert_eq!(usage_val["windows"][0]["used_percent"], 75.0);
        assert_eq!(usage_val["windows"][0]["remaining_percent"], 25);
        assert_eq!(usage_val["windows"][1]["used_percent"], 0.0);
        assert_eq!(usage_val["windows"][1]["remaining_percent"], 100);

        let spool_bad = dir.join("spool_bad");
        std::fs::create_dir_all(&spool_bad).unwrap();
        std::fs::write(
            spool_bad.join("good.json"),
            r#"{"agent":"codex","event":"completed"}"#,
        )
        .unwrap();
        std::fs::write(spool_bad.join("corrupt.json.1234.bad"), "{bad").unwrap();
        std::fs::write(spool_bad.join("ignore.txt"), "stay").unwrap();
        let spool_items = inspect_spool_dir(&spool_bad);
        assert_eq!(spool_items.len(), 2);
        let bad_entry = spool_items
            .iter()
            .find(|i| i.file == "corrupt.json.1234.bad")
            .unwrap();
        assert!(bad_entry.quarantined && !bad_entry.valid_json);
        let good_entry = spool_items.iter().find(|i| i.file == "good.json").unwrap();
        assert!(!good_entry.quarantined && good_entry.valid_json);
        assert_eq!(check_spool_health(&spool_bad)["status"], "warn");
        let (spool_removed, spool_errs) = clear_spool_dir(&spool_bad);
        assert_eq!(spool_removed, 2);
        assert!(spool_errs.is_empty());
        assert!(spool_bad.join("ignore.txt").exists());
        assert!(inspect_spool_dir(&spool_bad).is_empty());

        let big_cfg = dir.join("big.json");
        std::fs::write(
            &big_cfg,
            format!(r#"{{"pad":"{}"}}"#, "x".repeat(1024 * 1024 + 64)),
        )
        .unwrap();
        assert!(load_settings_json_value(&big_cfg).is_err());

        assert!(build_cli_notify_event("codex", "invalid", None, None, None, None).is_err());
        let mixed_ev =
            build_cli_notify_event(" Codex ", " Completed ", Some("Done"), None, None, None)
                .unwrap();
        assert_eq!(mixed_ev.agent, "codex");
        assert_eq!(mixed_ev.event, "completed");
        let clean_ev = build_cli_notify_event(
            "   ",
            "completed",
            Some("# **Build**\n  done  "),
            Some("  line1\r\nline2  "),
            Some(&"s".repeat(200)),
            Some(r" E:\work\demo "),
        )
        .unwrap();
        assert_eq!(clean_ev.agent, "generic");
        assert_eq!(clean_ev.title_hint.as_deref(), Some("Build done"));
        assert_eq!(clean_ev.message.as_deref(), Some("line1 line2"));
        assert_eq!(clean_ev.cwd.as_deref(), Some(r"E:\work\demo"));
        assert_eq!(clean_ev.session_id.as_deref().unwrap().chars().count(), 128);
        let long_title_ev =
            build_cli_notify_event("codex", "notify", Some(&"t".repeat(80)), None, None, None)
                .unwrap();
        assert_eq!(
            long_title_ev.title_hint.as_deref().unwrap().chars().count(),
            40
        );
        let fallback_ev = build_cli_notify_event(
            "codex",
            "notify",
            Some("   "),
            Some("   "),
            Some("   "),
            Some(r"E:\work\proj-x"),
        )
        .unwrap();
        assert_eq!(fallback_ev.title_hint.as_deref(), Some("proj-x"));
        assert!(fallback_ev.message.is_none());
        assert!(fallback_ev
            .session_id
            .as_deref()
            .unwrap()
            .starts_with("adhoc-cli-"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn next_wait_sleep_caps_remaining_time_and_clamps_interval() {
        use std::time::Duration;
        assert_eq!(
            next_wait_sleep(0, Duration::from_secs(100), 0),
            Some(Duration::from_secs(1))
        );
        assert_eq!(
            next_wait_sleep(0, Duration::from_secs(100), 999),
            Some(Duration::from_secs(60))
        );
        assert_eq!(
            next_wait_sleep(10, Duration::from_secs(8), 5),
            Some(Duration::from_secs(2))
        );
        assert_eq!(next_wait_sleep(10, Duration::from_secs(10), 5), None);
        assert_eq!(next_wait_sleep(10, Duration::from_secs(12), 5), None);
    }

    #[test]
    fn spool_rejects_non_object_json_and_tail_logs_reject_directory() {
        let dir =
            std::env::temp_dir().join(format!("agentbell-spool-tail-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("001-arr.json"), b"[]").unwrap();
        let items = inspect_spool_dir(&dir);
        assert_eq!(items.len(), 1);
        assert!(!items[0].valid_json);
        assert!(read_tail_lines_filtered(&dir, 10, 4096, None).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_run_event_normalizes_agent_and_ignores_blank_cwd() {
        let ev1 = build_run_event(
            "  Codex  ",
            &["cargo".into(), "test".into()],
            None,
            Some("   "),
            RunOutcome {
                exit_code: 0,
                elapsed_secs: 2,
                spawn_error: None,
            },
            Lang::En,
        );
        assert_eq!(ev1.agent, "codex");
        assert!(ev1.cwd.as_deref().map(str::trim) != Some(""));

        let ev2 = build_run_event(
            "   ",
            &["echo".into()],
            None,
            Some(r"  E:\work\demo  "),
            RunOutcome {
                exit_code: 0,
                elapsed_secs: 1,
                spawn_error: None,
            },
            Lang::En,
        );
        assert_eq!(ev2.agent, "generic");
        assert_eq!(ev2.cwd.as_deref(), Some(r"E:\work\demo"));
    }

    #[test]
    fn inspect_log_and_backup_dirs_skip_non_regular_entries() {
        let dir =
            std::env::temp_dir().join(format!("agentbell-nonreg-inspect-{}", uuid::Uuid::new_v4()));
        let logs = dir.join("logs");
        std::fs::create_dir_all(logs.join("gui.log")).unwrap();
        std::fs::write(logs.join("gui.log.1"), b"123").unwrap();
        let found_logs = inspect_log_files(&logs);
        assert_eq!(found_logs.len(), 1);
        assert_eq!(
            found_logs[0].0.file_name().and_then(|n| n.to_str()),
            Some("gui.log.1")
        );

        let backups = dir.join("backups").join("codex");
        std::fs::create_dir_all(backups.join("nested_dir")).unwrap();
        std::fs::write(backups.join("config.toml.bak"), b"ok").unwrap();
        let found_backups = inspect_backups_dir(&dir.join("backups"));
        assert_eq!(found_backups.len(), 1);
        assert_eq!(found_backups[0].file, "config.toml.bak");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
