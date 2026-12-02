use agentbell_core::event::{agent_display_name, Event};
use agentbell_core::{ipc, mapping, paths, session, usage, util};
use chrono::TimeZone;
use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

mod codex_health;
mod integrations;

/// 技能包内嵌进程序：安装时不依赖源码目录是否存在。
const SKILL_MD: &str = include_str!("../../../skills/agentbell-notify/SKILL.md");

#[derive(Parser)]
#[command(name = "agentbell-cli", version, about = "AgentBell 命令行接入与运维工具")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// 作为智能体 hook 客户端运行：从 stdin 读取 payload，转成标准事件
    Hook {
        #[arg(long)]
        agent: String,
        /// prompt | stop | permission | error | notify
        #[arg(long)]
        event: String,
        /// 把原始 stdin 落盘，便于采样真实 payload
        #[arg(long)]
        dump_stdin: bool,
        /// 安装器写入的托管标记，执行时忽略
        #[arg(long, hide = true)]
        managed_by: Option<String>,
    },
    /// 从命令行主动发出一条提醒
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
    /// 接入某个智能体
    Install {
        #[arg(long)]
        agent: String,
        #[arg(long)]
        dry_run: bool,
        ///（仅 ZCode）hook 增加 --dump-stdin，用于采集真实 payload 验证字段
        #[arg(long)]
        dump_stdin: bool,
    },
    /// 卸载某个智能体的接入
    Uninstall {
        #[arg(long)]
        agent: String,
        /// 只输出将改动的内容，不落盘
        #[arg(long)]
        dry_run: bool,
    },
    /// 安装到当前用户目录并注册开机自启
    Setup {
        /// 不写入开机自启
        #[arg(long)]
        no_autostart: bool,
    },
    /// 自检
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// 查询后台状态
    Status,
    /// 查询本机 Codex 额度快照（配额用量告警的数据源，只读不联网）
    Usage {
        /// 以 JSON 输出完整快照
        #[arg(long)]
        json: bool,
    },
    /// 确认全部提醒并收起卡片
    Ack,
    /// 打开主界面的待处理列表（三区工作台；与 open list pending 等价）
    List,
    /// 打开主界面：open [overview|list|settings] [pending|history|agents]。
    /// 不带参数＝按上次停留的落点打开；页签只在 list 视图下生效。
    Open {
        /// 一级视图：overview（概览）/ list（列表）/ settings（设置）
        view: Option<String>,
        /// 列表页签：pending（待处理）/ history（历史记录）/ agents（按助手与项目）
        tab: Option<String>,
    },
    /// 确认单条提醒
    AckOne {
        #[arg(long)]
        id: String,
    },
    /// 静音提示音与语音；不带参数为 30 分钟，0 取消
    Mute {
        #[arg(long)]
        minutes: Option<u64>,
    },
    /// 取消静音
    Unmute,
    /// 让后台正常退出（释放托盘图标）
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
                eprintln!("接入失败：{e}");
                std::process::exit(1);
            }
        },
        Cmd::Uninstall { agent, dry_run } => match uninstall(&agent, dry_run) {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => {
                eprintln!("卸载失败：{e}");
                std::process::exit(1);
            }
        },
        Cmd::Setup { no_autostart } => match setup(no_autostart) {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => {
                eprintln!("安装失败：{e}");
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
                eprintln!("后台未运行或不可达：{e}");
                std::process::exit(1);
            }
        },
        Cmd::List => match runtime().block_on(ipc::send_command("list", json!({}))) {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => {
                eprintln!("后台未运行或不可达：{e}");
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
                    eprintln!("后台未运行或不可达：{e}");
                    std::process::exit(1);
                }
            }
        }
        Cmd::AckOne { id } => {
            match runtime().block_on(ipc::send_command("ack_one", json!({ "target_id": id }))) {
                Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
                Err(e) => {
                    eprintln!("后台未运行或不可达：{e}");
                    std::process::exit(1);
                }
            }
        }
        Cmd::Mute { minutes } => {
            let payload = json!({ "minutes": minutes });
            match runtime().block_on(ipc::send_command("mute", payload)) {
                Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
                Err(e) => {
                    eprintln!("后台未运行或不可达：{e}");
                    std::process::exit(1);
                }
            }
        }
        Cmd::Unmute => match runtime().block_on(ipc::send_command("unmute", json!({}))) {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => {
                eprintln!("后台未运行或不可达：{e}");
                std::process::exit(1);
            }
        },
        Cmd::Quit => match runtime().block_on(ipc::send_command("quit", json!({}))) {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => eprintln!("后台未运行：{e}"),
        },
        Cmd::Status => match runtime().block_on(ipc::send_command("status", json!({}))) {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => {
                eprintln!("后台未运行或不可达：{e}");
                std::process::exit(1);
            }
        },
        Cmd::Usage { json: as_json } => {
            let Some(dir) = agentbell_core::usage::codex_sessions_dir() else {
                eprintln!("未找到 Codex 会话目录（未安装 Codex 或目录被移走）");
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
                    eprintln!("最近的 Codex 会话文件里没有可用的额度快照（可能久未使用或由 API Key 登录）");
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
        "快照时间未知".to_string()
    } else {
        format!("快照时间 {observed}")
    };
    println!("Codex 额度快照（取自本机会话记录，{observed}）");
    for window in &snapshot.windows {
        let remaining = usage::remaining_percent(window, now_unix);
        let exact = chrono::Local
            .timestamp_opt(window.resets_at, 0)
            .single()
            .map(|t| t.format("%m-%d %H:%M").to_string())
            .unwrap_or_default();
        // 窗口已过重置时刻的快照只反映上一轮窗口，如实标注已重置。
        let reset_text = if window.resets_at > now_unix {
            let countdown =
                usage::reset_countdown_label(window.window_minutes, window.resets_at - now_unix);
            format!("{countdown}后重置（{exact}）")
        } else {
            format!("窗口已重置（{exact}），等待新数据")
        };
        println!(
            "  {}：已用 {:.0}%（剩 {}%）· {}",
            usage::window_display_name(window.window_minutes),
            window.used_percent,
            remaining,
            reset_text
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

    let payload: Value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({}));
    if event == "prompt" {
        if let Some(hint) = mapping::map_prompt(&payload) {
            if !hint.session_id.is_empty() {
                let _ = session::save_hint(&hint.session_id, &hint.title, &hint.cwd);
            }
        }
        // prompt 只记标题线索，不发提醒。
        return;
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
        .ok_or_else(|| "未检测到 ZCode（~/.zcode/cli/config.json）".to_string())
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
        .ok_or_else(|| "无法定位当前程序目录".to_string())?;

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
        let _ = runtime().block_on(ipc::send_command("quit", json!({})));
        for _ in 0..20 {
            std::thread::sleep(std::time::Duration::from_millis(150));
            if std::fs::OpenOptions::new()
                .append(true)
                .open(&target_exe)
                .is_ok()
            {
                break;
            }
        }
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
            std::fs::rename(&to, &old).map_err(|e| format!("复制 {name} 失败：{e}"))?;
            std::fs::copy(&from, &to)
                .map_err(|e| format!("替换 {name} 失败（旧文件已留作 .old）：{e}"))?;
        }
        copied.push(name);
    }
    if copied.is_empty() && skipped.is_empty() {
        return Err("同目录下没有找到可安装的 AgentBell 程序".into());
    }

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
                return Err(format!(
                    "写入开机自启失败：{}",
                    String::from_utf8_lossy(&output.stderr)
                ));
            }
        }
    }
    #[cfg(not(windows))]
    {
        // macOS（launchd）/Linux（桌面自启动文件）的开机自启见 docs/cross-platform-plan.md，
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
            "请从安装目录启动 agentbell.exe；若已有旧实例在运行，先退出旧实例。"
        } else {
            "请从安装目录启动 agentbell；建议把它加入系统的登录自启动项。"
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
        other => Err(format!("暂不支持的智能体：{other}")),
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
        .ok_or_else(|| format!("无法定位 {exe_name}"))?;
    if sibling.exists() {
        Ok(sibling)
    } else {
        Err(format!("未找到 {exe_name}（尝试过 {}）", sibling.display()))
    }
}

fn install_zcode(dry_run: bool, dump_stdin: bool) -> Result<Value, String> {
    let config_path = zcode_config_path()?;
    let raw = std::fs::read_to_string(&config_path).map_err(|e| e.to_string())?;
    let mut cfg: Value = serde_json::from_str(&raw).map_err(|e| format!("配置不是合法 JSON：{e}"))?;
    let exe = paths::cli_source()
        .map_err(|e| e.to_string())?
        .to_string_lossy()
        .to_string();

    let root = cfg
        .as_object_mut()
        .ok_or_else(|| "配置顶层不是对象".to_string())?;

    let mut changes: Vec<String> = Vec::new();

    let hooks = root.entry("hooks").or_insert_with(|| json!({}));
    let hooks_obj = hooks
        .as_object_mut()
        .ok_or_else(|| "hooks 不是对象".to_string())?;
    if !hooks_obj
        .get("enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        hooks_obj.insert("enabled".into(), json!(true));
        changes.push("hooks.enabled = true（注意：总开关打开后，配置里其他闲置 hooks 也会启用）".into());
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
        changes.push(format!(
            "检测到 {user_hooks} 条用户已有的通知 hook：原样保留，AgentBell 条目追加在其后（链式转发，两边都会触发）"
        ));
    }

    let events = hooks_obj.entry("events").or_insert_with(|| json!({}));
    let events_obj = events
        .as_object_mut()
        .ok_or_else(|| "hooks.events 不是对象".to_string())?;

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
            .ok_or_else(|| format!("hooks.events.{native} 不是数组"))?;
        let before = arr.len();
        arr.retain(|entry| !is_managed_entry(entry));
        arr.push(json!({ "hooks": [managed_hook(&exe, "zcode", mapped, dump_stdin)] }));
        if arr.len() != before {
            changes.push(format!("events.{native} 已更新 AgentBell 条目"));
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
            .ok_or_else(|| "mcp 不是对象".to_string())?
            .entry("servers".to_string())
            .or_insert_with(|| json!({}));
        let servers_obj = servers
            .as_object_mut()
            .ok_or_else(|| "mcp.servers 不是对象".to_string())?;
        let existing = servers_obj.get("agentbell");
        let target = json!({
            "type": "stdio",
            "command": mcp_exe.to_string_lossy(),
            "args": [],
            "timeoutMs": 30000
        });
        if existing != Some(&target) {
            servers_obj.insert("agentbell".into(), target);
            changes.push("mcp.servers.agentbell = stdio 接口服务".into());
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
        std::fs::write(&tmp, rendered.as_bytes()).map_err(|e| format!("写入失败：{e}"))?;
        std::fs::rename(&tmp, &config_path).map_err(|e| format!("替换失败：{e}"))?;
    }

    // 技能包：~/.zcode/skills 自动发现，无需登记。
    if let Some(skill_dir) = paths::zcode_skill_dir() {
        let target = skill_dir.join("agentbell-notify").join("SKILL.md");
        std::fs::create_dir_all(target.parent().unwrap_or(&skill_dir))
            .map_err(|e| format!("创建技能目录失败：{e}"))?;
        std::fs::write(&target, SKILL_MD).map_err(|e| format!("写入技能失败：{e}"))?;
        skill_installed = true;
        changes.push("技能包 agentbell-notify 已写入 ~/.zcode/skills".into());
    }

    let mut out = json!({
        "ok": true,
        "agent": "zcode",
        "path": config_path.to_string_lossy(),
        "changes": changes,
        "action": "请新建一个 ZCode 会话，hooks 才会生效"
    });
    if let Some(backup) = backed_up {
        out["backups"] = json!([backup.to_string_lossy()]);
    }
    if dump_stdin {
        out["dump_stdin"] = json!(true);
        out["dump_hint"] = json!("真实 payload 落盘在 %LOCALAPPDATA%\\AgentBell\\logs\\payload-zcode-*.json，采集完请重跑 install 去掉该开关");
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
                return Err("ZCode 卸载暂不支持 --dry-run".into());
            }
            uninstall_zcode(agent)
        }
        "claudecode" => integrations::uninstall_claudecode(dry_run),
        "qodercn" | "qoder" => integrations::uninstall_qoder(dry_run),
        "workbuddy" => integrations::uninstall_workbuddy(dry_run),
        "codex" => integrations::uninstall_codex(dry_run),
        "trae" | "trae-cn" => integrations::uninstall_trae(dry_run),
        "dsh" => integrations::uninstall_dsh(dry_run, None),
        other => Err(format!("暂不支持的智能体：{other}")),
    }
}

fn uninstall_zcode(agent: &str) -> Result<Value, String> {
    if agent != "zcode" {
        return Err(format!("暂不支持的智能体：{agent}"));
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
                    .push_str(&format!("备份已过期（原文件不存在）：{}；", original.display()));
            }
        }
        Err(e) => {
            restore_note = format!("备份还原中断（备份已保留，可修复后重跑卸载）：{e}；");
        }
    }
    let config_reverted = !restored.is_empty();

    let mut removed = 0usize;
    let mut mcp_removed = false;
    if !config_reverted {
        // 无备份可还原：精确移除 hooks 与 MCP 里 AgentBell 自己登记的条目。
        let raw = std::fs::read_to_string(&config_path).map_err(|e| e.to_string())?;
        let mut cfg: Value =
            serde_json::from_str(&raw).map_err(|e| format!("配置不是合法 JSON：{e}"))?;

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
            std::fs::write(&tmp, rendered.as_bytes()).map_err(|e| format!("写入失败：{e}"))?;
            std::fs::rename(&tmp, &config_path).map_err(|e| format!("替换失败：{e}"))?;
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
        return Ok(json!({"ok": true, "agent": "zcode", "removed": 0, "note": "没有找到 AgentBell 托管条目"}));
    }

    let mut out = json!({
        "ok": true,
        "agent": "zcode",
        "path": config_path.to_string_lossy(),
        "removed": removed,
        "mcp_removed": mcp_removed,
        "skill_removed": skill_removed,
        "action": "请新建一个 ZCode 会话使变更生效"
    });
    if config_reverted {
        out["restored"] = json!(
            restored
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect::<Vec<_>>()
        );
        out["note"] = json!("已用安装前备份整体还原配置文件（安装后手工改动也回到安装前状态）");
    }
    if !restore_note.is_empty() {
        out["restore_note"] = json!(restore_note);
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
    checks.push(("插件注册", registered, registry.to_string_lossy().to_string()));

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
    checks.push(("插件启用", enabled, "enabledPlugins".into()));

    let known = plugins.join("known_marketplaces.json");
    let market_ok = std::fs::read_to_string(&known)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .map(|v| v.get("agentbell-local").is_some())
        .unwrap_or(false);
    checks.push(("本地市场", market_ok, "agentbell-local".into()));

    let hooks_path = plugin_root.join("hooks").join("hooks.json");
    let hook_count = std::fs::read_to_string(&hooks_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v.get("hooks").and_then(|h| h.as_object()).map(|o| o.len()))
        .unwrap_or(0);
    checks.push(("Hook 事件", hook_count >= 6, format!("{hook_count} 个事件")));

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
    checks.push(("MCP 服务", mcp_ok, mcp_config.to_string_lossy().to_string()));

    let skill = base
        .join("skills")
        .join("agentbell-notify")
        .join("SKILL.md");
    let skill_ok = skill.exists();
    checks.push(("技能包", skill_ok, skill.to_string_lossy().to_string()));

    let total = checks.len();
    let passed = checks.iter().filter(|(_, ok, _)| *ok).count();
    let missing: Vec<String> = checks
        .iter()
        .filter(|(_, ok, _)| !*ok)
        .map(|(name, _, detail)| format!("{name}（{detail}）"))
        .collect();
    let detail = if missing.is_empty() {
        format!("{passed}/{total} 项通过：插件已启用、{hook_count} 个 hook、MCP、Skill")
    } else {
        format!("{passed}/{total} 项通过；未通过：{}", missing.join("；"))
    };
    json!({
        "item": "WorkBuddy 接入",
        "status": if missing.is_empty() { "pass" } else { "warn" },
        "detail": detail,
        "checks": checks
            .iter()
            .map(|(name, ok, d)| json!({"item": name, "ok": ok, "detail": d}))
            .collect::<Vec<_>>(),
        "fix": if missing.is_empty() { "" } else { "运行 agentbell-cli install --agent workbuddy" },
    })
}

fn doctor() -> Value {
    let mut items = Vec::new();

    let status = runtime().block_on(ipc::send_command("status", json!({})));
    items.push(match &status {
        Ok(v) => json!({"item": "后台进程", "status": "pass", "detail": v}),
        Err(e) => json!({"item": "后台进程", "status": "fail", "detail": e, "fix": format!("启动 {}", paths::daemon_exe_name())}),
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
                    "item": "ZCode 接入",
                    "status": "pass",
                    "detail": format!("{count} 个托管条目，hooks.enabled=true；MCP {}；技能包 {}",
                        if mcp_ok {"已登记"} else {"未登记"},
                        if skill_ok {"已安装"} else {"未安装"}),
                })
            } else if !missing_exe.is_empty() {
                json!({
                    "item": "ZCode 接入",
                    "status": "fail",
                    "detail": format!("托管条目指向不存在的程序：{}", missing_exe.join("；")),
                    "fix": "运行 agentbell-cli setup 后再 install --agent zcode",
                })
            } else {
                json!({"item": "ZCode 接入", "status": "warn", "detail": "未接入或 hooks 未启用", "fix": "运行 agentbell-cli install --agent zcode"})
            }
        }
        Err(e) => json!({"item": "ZCode 接入", "status": "warn", "detail": e}),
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
            "item": "Claude Code 接入",
            "status": if cc_ok {"pass"} else {"warn"},
            "detail": cc_settings.to_string_lossy(),
            "fix": "运行 agentbell-cli install --agent claudecode",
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
            "item": "Qoder CN 接入",
            "status": if qoder_ok {"pass"} else {"warn"},
            "detail": qoder_registry.to_string_lossy(),
            "fix": "运行 agentbell-cli install --agent qodercn",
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
            "item": "Trae 接入",
            "status": if trae_hook_count >= 3 && trae_skill {"pass"} else {"warn"},
            "detail": format!(
                "{}（{trae_hook_count} 个托管 hook；技能包 {}；需在 Trae 设置 > Hooks 开启全局 Hook 并选「本地自动运行」）",
                trae_hooks.to_string_lossy(),
                if trae_skill {"已安装"} else {"未安装"}
            ),
            "fix": "运行 agentbell-cli install --agent trae",
        }));
    }

    items.push(match codex_health::config_path() {
        Ok(config) => codex_health::check(&config),
        Err(error) => json!({"item": "Codex 接入", "status": "warn", "detail": error}),
    });

    items.push(integrations::dsh_health());

    // 接入安全网（1.3 第 12 条）：接入备份是否存在、能否一键还原。
    items.push(integrations::backup_health());

    let writable = paths::ensure_dirs()
        .and_then(|_| std::fs::write(paths::data_dir().join("doctor.tmp"), b"ok"))
        .is_ok();
    items.push(json!({
        "item": "数据目录",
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
    println!("AgentBell 自检 {}", agentbell_core::VERSION);
    if let Some(items) = report.get("items").and_then(|i| i.as_array()) {
        for item in items {
            let state = item.get("status").and_then(|s| s.as_str()).unwrap_or("?");
            let mark = match state {
                "pass" => "通过",
                "warn" => "警告",
                _ => "失败",
            };
            let name = item.get("item").and_then(|s| s.as_str()).unwrap_or("");
            let detail = item
                .get("detail")
                .map(|d| d.to_string())
                .unwrap_or_default();
            println!("[{mark}] {name}  {detail}");
            if let Some(fix) = item
                .get("fix")
                .and_then(|f| f.as_str())
                .filter(|f| !f.is_empty())
            {
                println!("       修复：{fix}");
            }
        }
    }
    let _ = agent_display_name("zcode");
}
