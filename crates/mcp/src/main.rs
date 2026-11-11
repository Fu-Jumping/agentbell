//! AgentBell MCP 服务：stdio JSON-RPC，把 notify/status/ack/list_pending 暴露给任意 MCP 客户端。
//! 约束：stdout 只允许输出协议消息，日志一律写 stderr。

use agentbell_core::event::{level_for, Event};
use agentbell_core::ipc;
use agentbell_core::util;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

fn main() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(err) => {
                eprintln!("stdin error: {err}");
                break;
            }
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(err) => {
                eprintln!("bad json: {err}");
                continue;
            }
        };
        let Some(method) = message.get("method").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(id) = message.get("id").cloned() else {
            continue; // notification，不回复
        };
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));

        let response = match dispatch(&runtime, method, &params) {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": code, "message": message}
            }),
        };
        if writeln!(stdout, "{response}").is_err() {
            break;
        }
        let _ = stdout.flush();
    }
}

fn dispatch(
    runtime: &tokio::runtime::Runtime,
    method: &str,
    params: &Value,
) -> Result<Value, (i64, String)> {
    match method {
        "initialize" => Ok(json!({
            "protocolVersion": params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or("2024-11-05"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "agentbell", "version": agentbell_core::VERSION}
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or((-32602, "缺少 tools/call.name".to_string()))?;
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match call_tool(runtime, name, &args) {
                Ok(value) => Ok(value),
                Err(message) => Ok(json!({
                    "content": [{"type": "text", "text": message}],
                    "isError": true
                })),
            }
        }
        other => Err((-32601, format!("未知方法：{other}"))),
    }
}

fn tools() -> Value {
    json!([
        {
            "name": "notify",
            "description": "向 AgentBell 发送一条提醒（完成/待处理/异常），由后台弹出置顶卡片并语音播报。需 agentbell.exe 正在运行。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "agent": {"type": "string", "description": "智能体标识，如 codex、zcode、qoder、workbuddy、dsh"},
                    "event": {"type": "string", "enum": ["completed", "needs_input", "error", "notify"], "description": "提醒类型，默认 completed"},
                    "title": {"type": "string", "description": "对话标题，建议 40 字以内"},
                    "message": {"type": "string", "description": "补充信息，200 字以内"},
                    "session_id": {"type": "string", "description": "会话 ID，用于去重"},
                    "cwd": {"type": "string", "description": "项目目录"}
                },
                "required": ["title"]
            }
        },
        {
            "name": "status",
            "description": "查询 AgentBell 后台状态：当前提醒、待处理数量、是否静音。",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "ack",
            "description": "确认当前提醒，关闭卡片并清空待处理计数。",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "list_pending",
            "description": "查看当前未确认的提醒摘要。",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "mute",
            "description": "静音提示音与语音指定分钟数（缺省 30 分钟）；minutes 传 0 表示取消静音。卡片仍会显示。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "minutes": {"type": "integer", "description": "静音时长（分钟），0 取消静音"}
                }
            }
        }
    ])
}

fn call_tool(
    runtime: &tokio::runtime::Runtime,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    let result = match name {
        "notify" => notify(runtime, args)?,
        "status" => runtime.block_on(ipc::send_command("status", json!({})))?,
        "ack" => runtime.block_on(ipc::send_command("ack", json!({})))?,
        "list_pending" => {
            let status = runtime.block_on(ipc::send_command("status", json!({})))?;
            json!({
                "count": status.get("pending").cloned().unwrap_or(json!(0)),
                "pending": status.get("pending_items").cloned().unwrap_or(json!([])),
                "muted": status.get("muted").cloned().unwrap_or(json!(false)),
            })
        }
        "mute" => {
            let minutes = args.get("minutes").and_then(|v| v.as_u64()).unwrap_or(30);
            runtime.block_on(ipc::send_command("mute", json!({ "minutes": minutes })))?
        }
        other => return Err(format!("未知工具：{other}")),
    };
    Ok(json!({
        "content": [{"type": "text", "text": serde_json::to_string_pretty(&result).unwrap_or_default()}],
        "isError": false
    }))
}

fn notify(runtime: &tokio::runtime::Runtime, args: &Value) -> Result<Value, String> {
    let agent = args
        .get("agent")
        .and_then(|v| v.as_str())
        .unwrap_or("generic");
    let event = args
        .get("event")
        .and_then(|v| v.as_str())
        .unwrap_or("completed");
    if !matches!(event, "completed" | "needs_input" | "error" | "notify") {
        return Err(format!("不支持的事件类型：{event}"));
    }

    let mut ev = Event::new(agent, event, "mcp");
    ev.session_id = args
        .get("session_id")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    ev.cwd = args
        .get("cwd")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    ev.title_hint = args
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| util::title_hint(s, 40));
    ev.message = args
        .get("message")
        .and_then(|v| v.as_str())
        .map(|s| util::truncate(&util::clean_text(s), 200));
    ev.pid = Some(std::process::id());

    let level = level_for(event);
    let mut response = runtime
        .block_on(ipc::send_event_with(&ev, 800))
        .map_err(|e| format!("后台未运行或不可达：{e}"))?;
    if let Some(obj) = response.as_object_mut() {
        obj.insert("level".into(), json!(level));
    }
    Ok(response)
}
