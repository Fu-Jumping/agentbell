//! AgentBell MCP 服务：stdio JSON-RPC，把 notify/status/ack/list_pending/mute 暴露给任意 MCP 客户端。
//! 约束：stdout 只允许输出协议消息，日志一律写 stderr。
//! 给人看的文字（工具与参数描述、报错）走核心库五语词典；
//! 启动时用 lang_pref 判一次语言（与命令行、桌面程序同一份「界面语言」设置），进程内不再变。

use agentbell_core::event::{level_for, Event};
use agentbell_core::i18n::{t, t1, Key, Lang};
use agentbell_core::ipc;
use agentbell_core::util;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

fn main() {
    let lang = agentbell_core::lang_pref::lang();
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

        let response = match dispatch(&runtime, lang, method, &params) {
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
    lang: Lang,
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
        "tools/list" => Ok(json!({"tools": tools(lang)})),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or((-32602, t(Key::McpErrMissingCallName, lang).to_string()))?;
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match call_tool(runtime, lang, name, &args) {
                Ok(value) => Ok(value),
                Err(message) => Ok(json!({
                    "content": [{"type": "text", "text": message}],
                    "isError": true
                })),
            }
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
                    "title": {"type": "string", "description": t(Key::McpToolNotifyTitle, lang)},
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
                    "minutes": {"type": "integer", "description": t(Key::McpToolMuteMinutes, lang)}
                }
            }
        }
    ])
}

fn call_tool(
    runtime: &tokio::runtime::Runtime,
    lang: Lang,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    let result = match name {
        "notify" => notify(runtime, lang, args)?,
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
        other => return Err(t1(Key::McpErrUnknownTool, lang, other)),
    };
    Ok(json!({
        "content": [{"type": "text", "text": serde_json::to_string_pretty(&result).unwrap_or_default()}],
        "isError": false
    }))
}

fn notify(runtime: &tokio::runtime::Runtime, lang: Lang, args: &Value) -> Result<Value, String> {
    let agent = args
        .get("agent")
        .and_then(|v| v.as_str())
        .unwrap_or("generic");
    let event = args
        .get("event")
        .and_then(|v| v.as_str())
        .unwrap_or("completed");
    if !matches!(event, "completed" | "needs_input" | "error" | "notify") {
        return Err(t1(Key::McpErrUnsupportedEvent, lang, event));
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
        .map_err(|e| t1(Key::McpErrBackendUnreachable, lang, &e.to_string()))?;
    if let Some(obj) = response.as_object_mut() {
        obj.insert("level".into(), json!(level));
    }
    Ok(response)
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
        assert!(leaked.is_empty(), "英文工具清单里混入了 CJK 字符：{leaked:?}");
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
}
