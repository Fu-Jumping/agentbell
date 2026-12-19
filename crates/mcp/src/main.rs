//! AgentBell MCP 服务：stdio JSON-RPC 2.0，把 notify/status/ack/list_pending/mute 暴露给任意 MCP 客户端。
//! 约束：stdout 只允许输出协议消息，日志一律写 stderr。
//! 给人看的文字（工具与参数描述、报错）走核心库五语词典；
//! 每次处理请求时按 settings.json 修改时间动态判定语言（与桌面端、命令行同一份设置）。

use agentbell_core::event::{level_for, Event};
use agentbell_core::handoff;
use agentbell_core::history_stats;
use agentbell_core::i18n::{t, t1, Key, Lang};
use agentbell_core::ipc;
use agentbell_core::util;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-03-26", "2024-11-05"];
const DEFAULT_PROTOCOL_VERSION: &str = "2025-03-26";
const MAX_MCP_LINE_BYTES: usize = 2 * 1024 * 1024;
const MAX_MUTE_MINUTES: u64 = 7 * 24 * 60;
const MAX_MEETING_MINUTES: u64 = 24 * 60;
const MAX_SNOOZE_MINUTES: u64 = 24 * 60;
const MAX_ID_FIELD_LEN: usize = 128;

enum ReadLineStatus {
    Line(String),
    TooLong,
    Eof,
}

/// 有上限地读取一行输入，避免畸形超长行打满内存。
fn read_bounded_line(
    reader: &mut impl BufRead,
    max_bytes: usize,
) -> std::io::Result<ReadLineStatus> {
    let mut buf = Vec::new();
    let mut too_long = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if too_long {
                return Ok(ReadLineStatus::TooLong);
            }
            if buf.is_empty() {
                return Ok(ReadLineStatus::Eof);
            }
            return Ok(ReadLineStatus::Line(
                String::from_utf8_lossy(&buf).into_owned(),
            ));
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if !too_long {
                if buf.len() + pos > max_bytes {
                    too_long = true;
                } else {
                    buf.extend_from_slice(&available[..pos]);
                }
            }
            reader.consume(pos + 1);
            return if too_long {
                Ok(ReadLineStatus::TooLong)
            } else {
                Ok(ReadLineStatus::Line(
                    String::from_utf8_lossy(&buf).into_owned(),
                ))
            };
        }
        let len = available.len();
        if !too_long {
            if buf.len() + len > max_bytes {
                buf.clear();
                too_long = true;
            } else {
                buf.extend_from_slice(available);
            }
        }
        reader.consume(len);
    }
}

fn is_valid_request_id(id: &Value) -> bool {
    id.is_string() || id.is_i64() || id.is_u64()
}

fn request_id_or_null(obj: &serde_json::Map<String, Value>) -> Value {
    obj.get("id")
        .filter(|v| is_valid_request_id(v))
        .cloned()
        .unwrap_or(Value::Null)
}

fn rpc_error(id: Value, code: i64, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    })
}

fn main() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let stdin = std::io::stdin();
    let mut reader = std::io::BufReader::new(stdin.lock());
    let mut stdout = std::io::stdout();

    loop {
        let line = match read_bounded_line(&mut reader, MAX_MCP_LINE_BYTES) {
            Ok(ReadLineStatus::Line(line)) => line,
            Ok(ReadLineStatus::TooLong) => {
                let lang = agentbell_core::lang_pref::current_lang();
                let resp = rpc_error(
                    Value::Null,
                    -32600,
                    t1(Key::McpErrInvalidRequest, lang, "line exceeds size limit"),
                );
                if writeln!(stdout, "{resp}").is_err() {
                    break;
                }
                let _ = stdout.flush();
                continue;
            }
            Ok(ReadLineStatus::Eof) => break,
            Err(err) => {
                eprintln!("stdin error: {err}");
                break;
            }
        };
        let lang = agentbell_core::lang_pref::current_lang();
        let Some(response) = process_line(&runtime, lang, &line) else {
            continue;
        };
        if writeln!(stdout, "{response}").is_err() {
            break;
        }
        let _ = stdout.flush();
    }
}

fn process_line(runtime: &tokio::runtime::Runtime, lang: Lang, raw: &str) -> Option<Value> {
    let line = raw.trim();
    if line.is_empty() {
        return None;
    }
    let message: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(err) => {
            return Some(rpc_error(
                Value::Null,
                -32700,
                t1(Key::McpErrParseError, lang, &err.to_string()),
            ));
        }
    };
    let Some(obj) = message.as_object() else {
        return Some(rpc_error(
            Value::Null,
            -32600,
            t1(Key::McpErrInvalidRequest, lang, "message must be an object"),
        ));
    };
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(rpc_error(
            request_id_or_null(obj),
            -32600,
            t1(Key::McpErrInvalidRequest, lang, "jsonrpc must be \"2.0\""),
        ));
    }
    let Some(method_val) = obj.get("method") else {
        // 合法的客户端响应（带 result 或 error）静默忽略；其余缺少 method 视作无效请求。
        if obj.contains_key("result") || obj.contains_key("error") {
            return None;
        }
        return Some(rpc_error(
            request_id_or_null(obj),
            -32600,
            t1(Key::McpErrInvalidRequest, lang, "missing method"),
        ));
    };
    let Some(method) = method_val.as_str() else {
        return Some(rpc_error(
            request_id_or_null(obj),
            -32600,
            t1(Key::McpErrInvalidRequest, lang, "method must be a string"),
        ));
    };

    let Some(id_val) = obj.get("id") else {
        // notification（如 notifications/initialized、notifications/cancelled），不回复。
        return None;
    };
    if !is_valid_request_id(id_val) {
        return Some(rpc_error(
            Value::Null,
            -32600,
            t1(Key::McpErrInvalidRequest, lang, "invalid request id"),
        ));
    }
    let id = id_val.clone();

    let params = match obj.get("params") {
        None | Some(Value::Null) => json!({}),
        Some(v) if v.is_object() => v.clone(),
        Some(_) => {
            return Some(rpc_error(
                id,
                -32602,
                t1(Key::McpErrInvalidParams, lang, "params must be an object"),
            ));
        }
    };

    Some(match dispatch(runtime, lang, method, &params) {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => rpc_error(id, code, message),
    })
}

fn negotiate_protocol_version(requested: Option<&str>) -> &'static str {
    if let Some(req) = requested {
        if let Some(&matched) = SUPPORTED_PROTOCOL_VERSIONS.iter().find(|&&v| v == req) {
            return matched;
        }
    }
    DEFAULT_PROTOCOL_VERSION
}

fn dispatch(
    runtime: &tokio::runtime::Runtime,
    lang: Lang,
    method: &str,
    params: &Value,
) -> Result<Value, (i64, String)> {
    match method {
        "initialize" => {
            let requested = params.get("protocolVersion").and_then(Value::as_str);
            Ok(json!({
                "protocolVersion": negotiate_protocol_version(requested),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "agentbell", "version": agentbell_core::VERSION}
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools(lang)})),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .ok_or((-32602, t(Key::McpErrMissingCallName, lang).to_string()))?;
            let args = match params.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(v) if v.is_object() => v.clone(),
                Some(_) => {
                    return Err((
                        -32602,
                        t1(
                            Key::McpErrInvalidParams,
                            lang,
                            "arguments must be an object",
                        ),
                    ));
                }
            };
            call_tool(runtime, lang, name, &args)
        }
        other => Err((-32601, t1(Key::McpErrUnknownMethod, lang, other))),
    }
}

fn tools(lang: Lang) -> Value {
    json!([
        {
            "name": "notify",
            "description": t(Key::McpToolNotifyDesc, lang),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "agent": {"type": "string", "description": t(Key::McpToolNotifyAgent, lang)},
                    "event": {"type": "string", "enum": ["completed", "needs_input", "error", "notify"], "description": t(Key::McpToolNotifyEvent, lang)},
                    "title": {"type": "string", "minLength": 1, "description": t(Key::McpToolNotifyTitle, lang)},
                    "message": {"type": "string", "description": t(Key::McpToolNotifyMessage, lang)},
                    "session_id": {"type": "string", "description": t(Key::McpToolNotifySessionId, lang)},
                    "cwd": {"type": "string", "description": t(Key::McpToolNotifyCwd, lang)}
                },
                "required": ["title"]
            }
        },
        {
            "name": "status",
            "description": t(Key::McpToolStatusDesc, lang),
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "ack",
            "description": t(Key::McpToolAckDesc, lang),
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "list_pending",
            "description": t(Key::McpToolListPendingDesc, lang),
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "mute",
            "description": t(Key::McpToolMuteDesc, lang),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "minutes": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": MAX_MUTE_MINUTES,
                        "description": t(Key::McpToolMuteMinutes, lang)
                    }
                }
            }
        },
        {
            "name": "ack_one",
            "description": t(Key::McpToolAckOneDesc, lang),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "minLength": 1,
                        "description": t(Key::McpToolAckOneId, lang)
                    }
                },
                "required": ["id"]
            }
        },
        {
            "name": "pause",
            "description": t(Key::McpToolPauseDesc, lang),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "paused": {
                        "type": "boolean",
                        "description": t(Key::McpToolPausePaused, lang)
                    }
                }
            }
        },
        {
            "name": "meeting",
            "description": t(Key::McpToolMeetingDesc, lang),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "minutes": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": MAX_MEETING_MINUTES,
                        "description": t(Key::McpToolMeetingMinutes, lang)
                    }
                }
            }
        },
        {
            "name": "snooze",
            "description": t(Key::McpToolSnoozeDesc, lang),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": t(Key::McpToolSnoozeId, lang)
                    },
                    "minutes": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_SNOOZE_MINUTES,
                        "description": t(Key::McpToolSnoozeMinutes, lang)
                    }
                }
            }
        },
        {
            "name": "wake_snoozed",
            "description": t(Key::McpToolWakeSnoozedDesc, lang),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": t(Key::McpToolWakeSnoozedId, lang)
                    }
                }
            }
        },
        {
            "name": "recent_history",
            "description": t(Key::McpToolRecentHistoryDesc, lang),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "days": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 90,
                        "description": t(Key::McpToolRecentHistoryDays, lang)
                    },
                    "agent": {
                        "type": "string",
                        "description": t(Key::McpToolRecentHistoryAgent, lang)
                    },
                    "project": {
                        "type": "string",
                        "description": t(Key::McpToolRecentHistoryProject, lang)
                    },
                    "keyword": {
                        "type": "string",
                        "description": t(Key::McpToolRecentHistoryKeyword, lang)
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100,
                        "description": t(Key::McpToolRecentHistoryLimit, lang)
                    }
                }
            }
        },
        {
            "name": "activity_stats",
            "description": t(Key::McpToolActivityStatsDesc, lang),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "days": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 90,
                        "description": t(Key::McpToolActivityStatsDays, lang)
                    },
                    "format": {
                        "type": "string",
                        "enum": ["json", "markdown"],
                        "description": t(Key::McpToolActivityStatsFormat, lang)
                    }
                }
            }
        }
    ])
}

fn ipc_call<F>(runtime: &tokio::runtime::Runtime, lang: Lang, fut: F) -> Result<Value, String>
where
    F: std::future::Future<Output = Result<Value, String>>,
{
    let response = runtime
        .block_on(fut)
        .map_err(|e| t1(Key::McpErrBackendUnreachable, lang, &e))?;
    if response.get("ok").and_then(Value::as_bool) == Some(false) {
        let err = response
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("daemon rejected request");
        return Err(err.to_string());
    }
    Ok(response)
}

fn tool_error_result(message: String) -> Value {
    json!({
        "content": [{"type": "text", "text": message}],
        "isError": true
    })
}

fn optional_string_arg<'a>(
    lang: Lang,
    args: &'a Value,
    key: &str,
) -> Result<Option<&'a str>, (i64, String)> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err((
            -32602,
            t1(
                Key::McpErrInvalidParams,
                lang,
                &format!("{key} must be a string"),
            ),
        )),
    }
}

fn parse_bounded_minutes(
    lang: Lang,
    args: &Value,
    default: u64,
    max: u64,
) -> Result<u64, (i64, String)> {
    let Some(raw) = args.get("minutes") else {
        return Ok(default);
    };
    if raw.is_null() {
        return Ok(default);
    }
    let Some(value) = raw.as_u64() else {
        return Err((
            -32602,
            t1(
                Key::McpErrInvalidParams,
                lang,
                &format!("minutes must be an integer between 0 and {max}"),
            ),
        ));
    };
    if value > max {
        return Err((
            -32602,
            t1(
                Key::McpErrInvalidParams,
                lang,
                &format!("minutes must be an integer between 0 and {max}"),
            ),
        ));
    }
    Ok(value)
}

fn parse_mute_minutes(lang: Lang, args: &Value) -> Result<u64, (i64, String)> {
    parse_bounded_minutes(lang, args, 30, MAX_MUTE_MINUTES)
}

fn parse_meeting_minutes(lang: Lang, args: &Value) -> Result<u64, (i64, String)> {
    parse_bounded_minutes(lang, args, 60, MAX_MEETING_MINUTES)
}

fn parse_snooze_minutes(lang: Lang, args: &Value) -> Result<u64, (i64, String)> {
    let val = parse_bounded_minutes(lang, args, 5, MAX_SNOOZE_MINUTES)?;
    if val == 0 {
        return Err((
            -32602,
            t1(
                Key::McpErrInvalidParams,
                lang,
                &format!("minutes must be an integer between 1 and {MAX_SNOOZE_MINUTES}"),
            ),
        ));
    }
    Ok(val)
}

fn parse_ack_one_id(lang: Lang, args: &Value) -> Result<String, (i64, String)> {
    let id = optional_string_arg(lang, args, "id")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            (
                -32602,
                t1(
                    Key::McpErrInvalidParams,
                    lang,
                    "id is required and must be non-empty",
                ),
            )
        })?;
    Ok(util::truncate(id, MAX_ID_FIELD_LEN))
}

fn parse_pause_flag(lang: Lang, args: &Value) -> Result<bool, (i64, String)> {
    match args.get("paused") {
        None | Some(Value::Null) => Ok(true),
        Some(Value::Bool(v)) => Ok(*v),
        Some(_) => Err((
            -32602,
            t1(Key::McpErrInvalidParams, lang, "paused must be a boolean"),
        )),
    }
}

fn parse_optional_u64_range(
    lang: Lang,
    args: &Value,
    key: &str,
    min: u64,
    max: u64,
) -> Result<Option<u64>, (i64, String)> {
    let Some(raw) = args.get(key) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let Some(value) = raw.as_u64() else {
        return Err((
            -32602,
            t1(
                Key::McpErrInvalidParams,
                lang,
                &format!("{key} must be an integer between {min} and {max}"),
            ),
        ));
    };
    if value < min || value > max {
        return Err((
            -32602,
            t1(
                Key::McpErrInvalidParams,
                lang,
                &format!("{key} must be an integer between {min} and {max}"),
            ),
        ));
    }
    Ok(Some(value))
}

fn run_recent_history_from(
    path: &std::path::Path,
    lang: Lang,
    args: &Value,
) -> Result<Value, (i64, String)> {
    let days = parse_optional_u64_range(lang, args, "days", 1, 90)?.map(|v| v as u32);
    let limit = parse_optional_u64_range(lang, args, "limit", 1, 100)?.unwrap_or(20) as usize;
    let agent = optional_string_arg(lang, args, "agent")?;
    let project = optional_string_arg(lang, args, "project")?;
    let keyword = optional_string_arg(lang, args, "keyword")?;
    let (total, shown) = history_stats::query_history_now(
        path,
        &history_stats::HistoryFilter {
            agent,
            project,
            level: None,
            keyword,
            days,
        },
        limit,
    );
    Ok(json!({
        "total": total,
        "shown": shown.len(),
        "items": shown,
    }))
}

fn run_activity_stats_from(
    path: &std::path::Path,
    lang: Lang,
    args: &Value,
) -> Result<Value, (i64, String)> {
    let days = parse_optional_u64_range(lang, args, "days", 1, 90)?.unwrap_or(7) as u32;
    let format = optional_string_arg(lang, args, "format")?
        .unwrap_or("json")
        .trim()
        .to_ascii_lowercase();
    if !matches!(format.as_str(), "json" | "markdown") {
        return Err((
            -32602,
            t1(
                Key::McpErrInvalidParams,
                lang,
                "format must be json or markdown",
            ),
        ));
    }
    if format == "markdown" {
        return Ok(Value::String(history_stats::render_digest_now(
            path, days, lang,
        )));
    }
    let stats = history_stats::activity_stats_now(path, days);
    Ok(serde_json::to_value(stats).unwrap_or_else(|_| json!({})))
}

fn build_notify_event(lang: Lang, args: &Value) -> Result<(Event, u8), (i64, String)> {
    let title = optional_string_arg(lang, args, "title")?
        .map(|s| util::title_hint(s, 40))
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            (
                -32602,
                t1(
                    Key::McpErrInvalidParams,
                    lang,
                    "title is required and must be non-empty",
                ),
            )
        })?;
    let agent = optional_string_arg(lang, args, "agent")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(|| "generic".to_string());
    let agent = util::truncate(&agent, MAX_ID_FIELD_LEN);
    let event = optional_string_arg(lang, args, "event")?
        .unwrap_or("completed")
        .trim()
        .to_ascii_lowercase();
    if !matches!(
        event.as_str(),
        "completed" | "needs_input" | "error" | "notify"
    ) {
        return Err((-32602, t1(Key::McpErrUnsupportedEvent, lang, &event)));
    }
    let session_id = optional_string_arg(lang, args, "session_id")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| util::truncate(s, MAX_ID_FIELD_LEN));
    let cwd = match optional_string_arg(lang, args, "cwd")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => None,
        Some(raw_cwd) => {
            if !handoff::is_safe_local_dir_path(raw_cwd) {
                return Err((
                    -32602,
                    t1(
                        Key::McpErrInvalidParams,
                        lang,
                        "cwd must be a safe absolute local path",
                    ),
                ));
            }
            Some(raw_cwd.to_string())
        }
    };
    let message = optional_string_arg(lang, args, "message")?
        .map(|s| util::truncate(&util::clean_text(s), 200))
        .filter(|s| !s.is_empty());

    let mut ev = Event::new(&agent, &event, "mcp");
    ev.session_id = session_id;
    ev.cwd = cwd;
    ev.title_hint = Some(title);
    ev.message = message;
    ev.pid = Some(std::process::id());
    Ok((ev, level_for(&event)))
}

fn format_list_pending_result(status: &Value) -> Value {
    json!({
        "count": status.get("pending").cloned().unwrap_or(json!(0)),
        "pending": status.get("pending_items").cloned().unwrap_or(json!([])),
        "snoozed": status.get("snoozed").cloned().unwrap_or(json!(0)),
        "snoozed_items": status.get("snoozed_items").cloned().unwrap_or(json!([])),
        "muted": status.get("muted").cloned().unwrap_or(json!(false)),
    })
}

fn call_tool(
    runtime: &tokio::runtime::Runtime,
    lang: Lang,
    name: &str,
    args: &Value,
) -> Result<Value, (i64, String)> {
    let exec_result = match name {
        "notify" => {
            let (ev, level) = build_notify_event(lang, args)?;
            ipc_call(runtime, lang, ipc::send_event_with(&ev, 800)).map(|mut resp| {
                if let Some(obj) = resp.as_object_mut() {
                    obj.insert("level".into(), json!(level));
                }
                resp
            })
        }
        "status" => ipc_call(runtime, lang, ipc::send_command("status", json!({}))),
        "ack" => ipc_call(runtime, lang, ipc::send_command("ack", json!({}))),
        "list_pending" => ipc_call(runtime, lang, ipc::send_command("status", json!({})))
            .map(|status| format_list_pending_result(&status)),
        "mute" => {
            let minutes = parse_mute_minutes(lang, args)?;
            ipc_call(
                runtime,
                lang,
                ipc::send_command("mute", json!({ "minutes": minutes })),
            )
        }
        "ack_one" => {
            let target_id = parse_ack_one_id(lang, args)?;
            ipc_call(
                runtime,
                lang,
                ipc::send_command("ack_one", json!({ "target_id": target_id })),
            )
        }
        "pause" => {
            let paused = parse_pause_flag(lang, args)?;
            ipc_call(
                runtime,
                lang,
                ipc::send_command("pause", json!({ "paused": paused })),
            )
        }
        "meeting" => {
            let minutes = parse_meeting_minutes(lang, args)?;
            ipc_call(
                runtime,
                lang,
                ipc::send_command("meeting", json!({ "minutes": minutes })),
            )
        }
        "snooze" => {
            let minutes = parse_snooze_minutes(lang, args)?;
            let target_id = optional_string_arg(lang, args, "id")?
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| util::truncate(s, MAX_ID_FIELD_LEN));
            let mut body = json!({ "minutes": minutes });
            if let Some(id) = target_id {
                body["target_id"] = json!(id);
            }
            ipc_call(runtime, lang, ipc::send_command("snooze", body))
        }
        "wake_snoozed" => {
            let target_id = optional_string_arg(lang, args, "id")?
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| util::truncate(s, MAX_ID_FIELD_LEN));
            let mut body = json!({});
            if let Some(id) = target_id {
                body["target_id"] = json!(id);
            }
            ipc_call(runtime, lang, ipc::send_command("wake", body))
        }
        "recent_history" => {
            let path = agentbell_core::paths::history_dir().join("reminders.jsonl");
            Ok(run_recent_history_from(&path, lang, args)?)
        }
        "activity_stats" => {
            let path = agentbell_core::paths::history_dir().join("reminders.jsonl");
            Ok(run_activity_stats_from(&path, lang, args)?)
        }
        other => return Err((-32602, t1(Key::McpErrUnknownTool, lang, other))),
    };
    Ok(match exec_result {
        Ok(Value::String(text)) => json!({
            "content": [{"type": "text", "text": text}],
            "isError": false
        }),
        Ok(result) => json!({
            "content": [{"type": "text", "text": serde_json::to_string_pretty(&result).unwrap_or_default()}],
            "isError": false
        }),
        Err(message) => tool_error_result(message),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 是否属于中日韩文字（表意文字、假名、谚文，以及配套的 CJK 标点与全角符号）。
    fn is_cjk(c: char) -> bool {
        matches!(
            c as u32,
            0x3000..=0x303F   // CJK 标点（。、「」等）
                | 0x3040..=0x30FF // 平假名 / 片假名
                | 0x3400..=0x4DBF // CJK 扩展 A
                | 0x4E00..=0x9FFF // CJK 统一表意文字
                | 0xAC00..=0xD7AF // 谚文音节
                | 0xF900..=0xFAFF // CJK 兼容表意文字
                | 0xFF00..=0xFFEF // 全角字符
        )
    }

    /// 英文档下，工具清单序列化后不含任何中日韩文字（防止漏改或词条串档）。
    #[test]
    fn english_tool_list_has_no_cjk() {
        let text = serde_json::to_string(&tools(Lang::En)).unwrap();
        let leaked: Vec<char> = text.chars().filter(|c| is_cjk(*c)).collect();
        assert!(
            leaked.is_empty(),
            "英文工具清单里混入了 CJK 字符：{leaked:?}"
        );
    }

    /// 五种语言下，每个工具的描述与每个参数的描述都非空（词典不缺项、不留空串）。
    #[test]
    fn every_description_nonempty_in_all_languages() {
        for lang in Lang::all() {
            let value = tools(lang);
            let tools_list = value.as_array().expect("tools 应该是数组");
            assert!(!tools_list.is_empty(), "{:?} 的工具清单为空", lang);
            for tool in tools_list {
                let name = tool.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let description = tool.get("description").and_then(|v| v.as_str());
                assert!(
                    description.is_some_and(|d| !d.trim().is_empty()),
                    "{:?} 下工具 {name} 的描述为空",
                    lang
                );
                let properties = tool
                    .get("inputSchema")
                    .and_then(|s| s.get("properties"))
                    .and_then(|p| p.as_object());
                if let Some(properties) = properties {
                    for (param, schema) in properties {
                        let description = schema.get("description").and_then(|v| v.as_str());
                        assert!(
                            description.is_some_and(|d| !d.trim().is_empty()),
                            "{:?} 下工具 {name} 的参数 {param} 描述为空",
                            lang
                        );
                    }
                }
            }
        }
    }

    /// 报错词条在五种语言下也都非空。
    #[test]
    fn error_messages_nonempty_in_all_languages() {
        for lang in Lang::all() {
            for key in [
                Key::McpErrMissingCallName,
                Key::McpErrUnknownMethod,
                Key::McpErrUnknownTool,
                Key::McpErrUnsupportedEvent,
                Key::McpErrBackendUnreachable,
            ] {
                let text = t(key, lang);
                assert!(!text.trim().is_empty(), "{:?} 下 {key:?} 的报错为空", lang);
            }
        }
    }

    /// 简中列与改动前写死的原句逐字一致（行为不变的保底对照）。
    #[test]
    fn zh_cn_matches_previous_hardcoded_text() {
        assert_eq!(
            t(Key::McpToolNotifyDesc, Lang::ZhCn),
            "向 AgentBell 发送一条提醒（完成/待处理/异常），由后台弹出置顶卡片并语音播报。需 agentbell.exe 正在运行。"
        );
        assert_eq!(
            t(Key::McpToolNotifyAgent, Lang::ZhCn),
            "智能体标识，如 codex、zcode、qoder、workbuddy、dsh"
        );
        assert_eq!(
            t(Key::McpToolNotifyEvent, Lang::ZhCn),
            "提醒类型，默认 completed"
        );
        assert_eq!(
            t(Key::McpToolNotifyTitle, Lang::ZhCn),
            "对话标题，建议 40 字以内"
        );
        assert_eq!(
            t(Key::McpToolNotifyMessage, Lang::ZhCn),
            "补充信息，200 字以内"
        );
        assert_eq!(
            t(Key::McpToolNotifySessionId, Lang::ZhCn),
            "会话 ID，用于去重"
        );
        assert_eq!(t(Key::McpToolNotifyCwd, Lang::ZhCn), "项目目录");
        assert_eq!(
            t(Key::McpToolStatusDesc, Lang::ZhCn),
            "查询 AgentBell 后台状态：当前提醒、待处理数量、是否静音。"
        );
        assert_eq!(
            t(Key::McpToolAckDesc, Lang::ZhCn),
            "确认当前提醒，关闭卡片并清空待处理计数。"
        );
        assert_eq!(
            t(Key::McpToolListPendingDesc, Lang::ZhCn),
            "查看当前未确认的提醒摘要。"
        );
        assert_eq!(
            t(Key::McpToolMuteDesc, Lang::ZhCn),
            "静音提示音与语音指定分钟数（缺省 30 分钟）；minutes 传 0 表示取消静音。卡片仍会显示。"
        );
        assert_eq!(
            t(Key::McpToolMuteMinutes, Lang::ZhCn),
            "静音时长（分钟），0 取消静音"
        );
        assert_eq!(
            t(Key::McpErrMissingCallName, Lang::ZhCn),
            "缺少 tools/call.name"
        );
        assert_eq!(t(Key::McpErrUnknownMethod, Lang::ZhCn), "未知方法：{}");
        assert_eq!(t(Key::McpErrUnknownTool, Lang::ZhCn), "未知工具：{}");
        assert_eq!(
            t(Key::McpErrUnsupportedEvent, Lang::ZhCn),
            "不支持的事件类型：{}"
        );
        assert_eq!(
            t(Key::McpErrBackendUnreachable, Lang::ZhCn),
            "后台未运行或不可达：{}"
        );
    }

    fn test_rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn jsonrpc_parse_and_invalid_request_errors() {
        let rt = test_rt();
        let bad_json = process_line(&rt, Lang::En, "{not json").unwrap();
        assert_eq!(bad_json["error"]["code"], -32700);
        assert_eq!(bad_json["id"], Value::Null);

        for raw in [
            "[]",
            "123",
            r#"{"method":"ping","id":1}"#,
            r#"{"jsonrpc":"1.0","method":"ping","id":1}"#,
            r#"{"jsonrpc":"2.0","id":1}"#,
            r#"{"jsonrpc":"2.0","method":42,"id":1}"#,
            r#"{"jsonrpc":"2.0","method":"ping","id":null}"#,
            r#"{"jsonrpc":"2.0","method":"ping","id":{"bad":1}}"#,
            r#"{"jsonrpc":"2.0","method":"ping","id":true}"#,
        ] {
            let resp = process_line(&rt, Lang::En, raw).expect(raw);
            assert_eq!(resp["error"]["code"], -32600, "input: {raw}");
        }
        // 客户端响应与通知应静默忽略。
        assert!(process_line(&rt, Lang::En, r#"{"jsonrpc":"2.0","id":1,"result":{}}"#).is_none());
        assert!(process_line(
            &rt,
            Lang::En,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
        )
        .is_none());
        assert!(process_line(&rt, Lang::En, "   ").is_none());
    }

    #[test]
    fn initialize_negotiates_supported_protocol_version() {
        let rt = test_rt();
        let ok = process_line(
            &rt,
            Lang::En,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
        )
        .unwrap();
        assert_eq!(ok["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(ok["result"]["serverInfo"]["name"], "agentbell");

        let fallback = process_line(
            &rt,
            Lang::En,
            r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"9999-01-01"}}"#,
        )
        .unwrap();
        assert_eq!(
            fallback["result"]["protocolVersion"],
            DEFAULT_PROTOCOL_VERSION
        );
    }

    #[test]
    fn tools_call_validates_args_and_returns_32602() {
        let rt = test_rt();
        for (raw, expected) in [
            (r#"{"jsonrpc":"2.0","id":1,"method":"unknown"}"#, -32601),
            (
                r#"{"jsonrpc":"2.0","id":2,"method":"ping","params":[]}"#,
                -32602,
            ),
            (
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{}}"#,
                -32602,
            ),
            (
                r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"nope"}}"#,
                -32602,
            ),
            (
                r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"notify","arguments":"bad"}}"#,
                -32602,
            ),
            (
                r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"notify","arguments":{}}}"#,
                -32602,
            ),
            (
                r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"notify","arguments":{"title":"   "}}}"#,
                -32602,
            ),
            (
                r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"notify","arguments":{"title":"ok","event":"weird"}}}"#,
                -32602,
            ),
            (
                r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"notify","arguments":{"title":"ok","cwd":"calc.exe"}}}"#,
                -32602,
            ),
            (
                r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"notify","arguments":{"title":"ok","cwd":"--gpu-launcher=calc.exe"}}}"#,
                -32602,
            ),
            (
                r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"mute","arguments":{"minutes":-5}}}"#,
                -32602,
            ),
            (
                r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"mute","arguments":{"minutes":10081}}}"#,
                -32602,
            ),
            (
                r#"{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"mute","arguments":{"minutes":"10"}}}"#,
                -32602,
            ),
        ] {
            let resp = process_line(&rt, Lang::En, raw).expect(raw);
            assert_eq!(resp["error"]["code"], expected, "input: {raw} -> {resp}");
        }
    }

    #[test]
    fn bounded_line_reader_rejects_oversized_frame_without_losing_next_line() {
        let data = b"aaaaaaaaaa\nok\n".to_vec();
        let mut cursor = std::io::Cursor::new(data);
        assert!(matches!(
            read_bounded_line(&mut cursor, 5).unwrap(),
            ReadLineStatus::TooLong
        ));
        match read_bounded_line(&mut cursor, 5).unwrap() {
            ReadLineStatus::Line(s) => assert_eq!(s, "ok"),
            _ => panic!("expected next line ok"),
        }
        assert!(matches!(
            read_bounded_line(&mut cursor, 5).unwrap(),
            ReadLineStatus::Eof
        ));
    }

    #[test]
    fn mute_defaults_to_30_when_absent_or_null() {
        assert_eq!(parse_mute_minutes(Lang::En, &json!({})).unwrap(), 30);
        assert_eq!(
            parse_mute_minutes(Lang::En, &json!({"minutes": null})).unwrap(),
            30
        );
        assert_eq!(
            parse_mute_minutes(Lang::En, &json!({"minutes": 0})).unwrap(),
            0
        );
        assert_eq!(
            parse_mute_minutes(Lang::En, &json!({"minutes": MAX_MUTE_MINUTES})).unwrap(),
            MAX_MUTE_MINUTES
        );
    }

    #[test]
    fn tools_list_exposes_all_twelve_tools() {
        let list = tools(Lang::En);
        let arr = list.as_array().unwrap();
        let names: Vec<&str> = arr
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .collect();
        assert_eq!(
            names,
            vec![
                "notify",
                "status",
                "ack",
                "list_pending",
                "mute",
                "ack_one",
                "pause",
                "meeting",
                "snooze",
                "wake_snoozed",
                "recent_history",
                "activity_stats"
            ]
        );
    }

    #[test]
    fn new_tools_validate_params_and_defaults() {
        assert_eq!(
            parse_ack_one_id(Lang::En, &json!({"id": " abc-123 "})).unwrap(),
            "abc-123"
        );
        assert!(parse_ack_one_id(Lang::En, &json!({})).is_err());
        assert!(parse_ack_one_id(Lang::En, &json!({"id": "   "})).is_err());
        assert!(parse_ack_one_id(Lang::En, &json!({"id": 42})).is_err());

        assert!(parse_pause_flag(Lang::En, &json!({})).unwrap());
        assert!(parse_pause_flag(Lang::En, &json!({"paused": null})).unwrap());
        assert!(!parse_pause_flag(Lang::En, &json!({"paused": false})).unwrap());
        assert!(parse_pause_flag(Lang::En, &json!({"paused": "yes"})).is_err());

        assert_eq!(parse_meeting_minutes(Lang::En, &json!({})).unwrap(), 60);
        assert_eq!(
            parse_meeting_minutes(Lang::En, &json!({"minutes": null})).unwrap(),
            60
        );
        assert_eq!(
            parse_meeting_minutes(Lang::En, &json!({"minutes": 0})).unwrap(),
            0
        );
        assert_eq!(
            parse_meeting_minutes(Lang::En, &json!({"minutes": MAX_MEETING_MINUTES})).unwrap(),
            MAX_MEETING_MINUTES
        );
        assert!(parse_meeting_minutes(Lang::En, &json!({"minutes": -1})).is_err());
        assert!(
            parse_meeting_minutes(Lang::En, &json!({"minutes": MAX_MEETING_MINUTES + 1})).is_err()
        );

        let rt = test_rt();
        for raw in [
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"ack_one","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"ack_one","arguments":{"id":"  "}}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"pause","arguments":{"paused":"nope"}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"meeting","arguments":{"minutes":-1}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"meeting","arguments":{"minutes":1441}}}"#,
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"snooze","arguments":{"minutes":0}}}"#,
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"snooze","arguments":{"minutes":1441}}}"#,
            r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"snooze","arguments":{"id":123}}}"#,
            r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"wake_snoozed","arguments":{"id":123}}}"#,
        ] {
            let resp = process_line(&rt, Lang::En, raw).expect(raw);
            assert_eq!(resp["error"]["code"], -32602, "input: {raw} -> {resp}");
        }
        assert_eq!(parse_snooze_minutes(Lang::En, &json!({})).unwrap(), 5);
        assert_eq!(
            parse_snooze_minutes(Lang::En, &json!({"minutes": null})).unwrap(),
            5
        );
        assert_eq!(
            parse_snooze_minutes(Lang::En, &json!({"minutes": 15})).unwrap(),
            15
        );
        assert!(parse_snooze_minutes(Lang::En, &json!({"minutes": 0})).is_err());
    }

    #[test]
    fn offline_history_and_stats_tools_filter_validate_and_render_digest() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("agentbell-mcp-hist-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("reminders.jsonl");
        let recent_ts = util::now_iso();
        let old_ts = "2020-01-01T10:00:00+00:00";
        let lines = [
            json!({
                "id": "h1",
                "agent": "codex",
                "event": "completed",
                "level": 1,
                "title": "Fix login bug",
                "message": "Passed checks",
                "project": "alpha",
                "cwd": r"E:\work\alpha",
                "occurred_at": recent_ts,
            })
            .to_string(),
            json!({
                "id": "h2",
                "agent": "workbuddy",
                "event": "needs_input",
                "level": 2,
                "title": "Approve deploy",
                "message": "Need ok",
                "project": "beta",
                "cwd": r"E:\work\beta",
                "occurred_at": old_ts,
            })
            .to_string(),
        ];
        std::fs::write(&file, format!("{}\n", lines.join("\n"))).unwrap();

        let filtered = run_recent_history_from(
            &file,
            Lang::En,
            &json!({"days": 7, "agent": "codex", "keyword": "login", "limit": 5}),
        )
        .unwrap();
        assert_eq!(filtered["total"], 1);
        assert_eq!(filtered["shown"], 1);
        assert_eq!(filtered["items"][0]["id"], "h1");

        let stats = run_activity_stats_from(&file, Lang::En, &json!({"days": 7, "format": "json"}))
            .unwrap();
        assert_eq!(stats["days"], 7);
        assert_eq!(stats["total"], 1);
        assert_eq!(stats["by_level"]["completed"], 1);

        for lang in Lang::all() {
            let md =
                run_activity_stats_from(&file, lang, &json!({"days": 7, "format": "markdown"}))
                    .unwrap();
            let text = md.as_str().expect("markdown format should return string");
            assert!(text.starts_with("# "));
            assert!(text.contains("alpha"));
        }

        let rt = test_rt();
        for raw in [
            r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"recent_history","arguments":{"days":0}}}"#,
            r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"recent_history","arguments":{"days":91}}}"#,
            r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"recent_history","arguments":{"days":"7"}}}"#,
            r#"{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"recent_history","arguments":{"limit":0}}}"#,
            r#"{"jsonrpc":"2.0","id":14,"method":"tools/call","params":{"name":"recent_history","arguments":{"limit":101}}}"#,
            r#"{"jsonrpc":"2.0","id":15,"method":"tools/call","params":{"name":"activity_stats","arguments":{"days":0}}}"#,
            r#"{"jsonrpc":"2.0","id":16,"method":"tools/call","params":{"name":"activity_stats","arguments":{"format":"xml"}}}"#,
        ] {
            let resp = process_line(&rt, Lang::En, raw).expect(raw);
            assert_eq!(resp["error"]["code"], -32602, "input: {raw} -> {resp}");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_pending_includes_snoozed_fields() {
        let populated = format_list_pending_result(&json!({
            "pending": 1,
            "pending_items": [{"id": "p1"}],
            "snoozed": 2,
            "snoozed_items": [{"id": "s1"}, {"id": "s2"}],
            "muted": true,
        }));
        assert_eq!(populated["count"], 1);
        assert_eq!(populated["pending"].as_array().unwrap().len(), 1);
        assert_eq!(populated["snoozed"], 2);
        assert_eq!(populated["snoozed_items"].as_array().unwrap().len(), 2);
        assert_eq!(populated["muted"], true);

        let defaults = format_list_pending_result(&json!({}));
        assert_eq!(defaults["count"], 0);
        assert_eq!(defaults["pending"], json!([]));
        assert_eq!(defaults["snoozed"], 0);
        assert_eq!(defaults["snoozed_items"], json!([]));
        assert_eq!(defaults["muted"], false);
    }

    #[test]
    fn jsonrpc_echoes_id_accepts_null_params_and_normalizes_event_and_format() {
        let rt = test_rt();
        let bad_method =
            process_line(&rt, Lang::En, r#"{"jsonrpc":"2.0","id":7,"method":42}"#).unwrap();
        assert_eq!(bad_method["error"]["code"], -32600);
        assert_eq!(bad_method["id"], 7);

        let missing_method =
            process_line(&rt, Lang::En, r#"{"jsonrpc":"2.0","id":"req-8"}"#).unwrap();
        assert_eq!(missing_method["error"]["code"], -32600);
        assert_eq!(missing_method["id"], "req-8");

        let ping_null = process_line(
            &rt,
            Lang::En,
            r#"{"jsonrpc":"2.0","id":9,"method":"ping","params":null}"#,
        )
        .unwrap();
        assert!(ping_null.get("result").is_some(), "{ping_null}");

        let list_null = process_line(
            &rt,
            Lang::En,
            r#"{"jsonrpc":"2.0","id":10,"method":"tools/list","params":null}"#,
        )
        .unwrap();
        assert_eq!(list_null["result"]["tools"].as_array().unwrap().len(), 12);

        let blank_name = process_line(
            &rt,
            Lang::En,
            r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"   "}}"#,
        )
        .unwrap();
        assert_eq!(blank_name["error"]["code"], -32602);

        let null_args = process_line(
            &rt,
            Lang::En,
            r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"recent_history","arguments":null}}"#,
        )
        .unwrap();
        assert!(null_args.get("error").is_none(), "{null_args}");

        let (ev1, lvl1) =
            build_notify_event(Lang::En, &json!({"title": "ok", "event": " Completed "})).unwrap();
        assert_eq!(ev1.event, "completed");
        assert_eq!(lvl1, 1);

        let (ev2, lvl2) =
            build_notify_event(Lang::En, &json!({"title": "ask", "event": "NEEDS_INPUT"})).unwrap();
        assert_eq!(ev2.event, "needs_input");
        assert_eq!(lvl2, 2);

        let dir = std::env::temp_dir().join(format!("agentbell-mcp-norm-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("reminders.jsonl");
        let rec = json!({
            "id": "n1",
            "agent": "codex",
            "event": "completed",
            "level": 1,
            "title": "done",
            "cwd": r"E:\work\demo",
            "project": "demo",
            "occurred_at": "2026-12-19T12:00:00+08:00",
        });
        std::fs::write(&file, format!("{rec}\n")).unwrap();
        let md =
            run_activity_stats_from(&file, Lang::En, &json!({"format": " Markdown "})).unwrap();
        assert!(md.is_string());
        let js = run_activity_stats_from(&file, Lang::En, &json!({"format": "JSON"})).unwrap();
        assert!(js.is_object());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_notify_event_normalizes_agent_casing_and_blank_fallback() {
        let (ev1, _) =
            build_notify_event(Lang::En, &json!({"title": "ok", "agent": "  Codex  "})).unwrap();
        assert_eq!(ev1.agent, "codex");

        let (ev2, _) =
            build_notify_event(Lang::En, &json!({"title": "ok", "agent": "   "})).unwrap();
        assert_eq!(ev2.agent, "generic");
    }
}
