//! hook payload → 标准事件的映射。
//! 纯函数：会话缓存的读写由调用方注入，便于测试与复用（CLI 与未来的服务端共用）。

use crate::event::Event;
use crate::session::SessionHint;
use crate::util;
use serde_json::Value;

/// UserPromptSubmit 提取出的会话标题线索，由调用方负责落盘。
#[derive(Debug, Clone, PartialEq)]
pub struct PromptHint {
    pub session_id: String,
    pub title: String,
    pub cwd: String,
}

fn pick<'a>(payload: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(value) = payload.get(key).and_then(|v| v.as_str()) {
            if !value.trim().is_empty() {
                return Some(value);
            }
        }
    }
    None
}

fn owned(payload: &Value, keys: &[&str]) -> Option<String> {
    pick(payload, keys).map(|s| s.to_string())
}

/// 工作目录：Claude 系用 `cwd`，Trae 的 hook 负载用 `workspace_roots`（数组）。
fn cwd_of(payload: &Value) -> Option<String> {
    owned(
        payload,
        &["cwd", "workspace", "working_directory", "workingDirectory"],
    )
    .or_else(|| {
        let roots = payload.get("workspace_roots")?;
        if let Some(s) = roots.as_str() {
            return (!s.trim().is_empty()).then(|| s.to_string());
        }
        roots
            .as_array()?
            .iter()
            .filter_map(|v| v.as_str())
            .find(|s| !s.trim().is_empty())
            .map(|s| s.to_string())
    })
}

/// payload 里的会话 ID（各家命名不一，多候选兼容）。
pub fn session_id_of(payload: &Value) -> Option<String> {
    owned(
        payload,
        &[
            "session_id",
            "sessionId",
            "conversation_id",
            "conversationId",
            "thread_id",
        ],
    )
}

/// 模型回复中明确表示「这不是成功完成」的高置信度特征。
/// 收紧为短文本 + 明确的出错前缀或不可歧义的限流/配额错误短语，
/// 避免正常开发回复里提到 rate limit / overloaded / timed out 被误报成异常。
const STRONG_ERROR_PHRASES: &[&str] = &[
    "使用量已超出",
    "超出配额",
    "请求配额",
    "quota exceeded",
    "rate limit exceeded",
    "rate_limit_exceeded",
    "too many requests",
    "服务暂不可用",
    "internal server error",
    "econnreset",
];

const ERROR_PREFIXES: &[&str] = &[
    "error:",
    "api error",
    "failed:",
    "request failed",
    "请求失败",
    "请求超时",
    "连接失败",
    "网络错误",
    "频率限制",
];

const SHORT_FAILURE_MARKERS: &[&str] = &[
    "频率限制",
    "rate limit",
    "rate_limit",
    "overloaded",
    "请求超时",
    "timed out",
    "连接失败",
    "网络错误",
];

fn is_failure_text(text: &str) -> bool {
    let cleaned = util::clean_text(text);
    if cleaned.is_empty() || cleaned.chars().count() > 320 {
        return false;
    }
    let lower = cleaned.to_ascii_lowercase();
    if STRONG_ERROR_PHRASES.iter().any(|m| lower.contains(m)) {
        return true;
    }
    if ERROR_PREFIXES.iter().any(|p| lower.starts_with(p)) {
        return true;
    }
    // HTTP 429/502/503 错误码前缀或独立状态码配合短文本。
    let has_http_status = cleaned.chars().count() <= 160
        && (lower.starts_with("429 ")
            || lower.starts_with("502 ")
            || lower.starts_with("503 ")
            || lower.contains("http 429")
            || lower.contains("status 429")
            || lower.contains("status 503"));
    if has_http_status {
        return true;
    }
    cleaned.chars().count() <= 80 && SHORT_FAILURE_MARKERS.iter().any(|m| lower.contains(m))
}

fn error_text_of(payload: &Value) -> Option<String> {
    for key in ["error", "error_details"] {
        if let Some(v) = payload.get(key) {
            if let Some(s) = v.as_str().filter(|s| !s.trim().is_empty()) {
                return Some(s.to_string());
            }
            if let Some(s) = v
                .get("message")
                .and_then(|m| m.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                return Some(s.to_string());
            }
        }
    }
    None
}

/// WorkBuddy 把与用户无关的宿主事件也塞进 `Notification` 通道，靠 `notification_type` 区分。
/// 以下类型不是「需要用户处理的新结果」，必须直接丢弃：
///
/// - `auth_success`：每次鉴权成功触发（每轮开工前、令牌刷新时），正文仅
///   `auth_success: <账号名>`。当成提醒会表现为「消息刚发出去就弹卡」。
/// - `idle_prompt`：宿主 SessionManager 的 `resetIdleTimer` 在助手进入 idle 后
///   用 `setTimeout(..., 6e4)`（60 秒）触发，正文固定为
///   `CodeBuddy is waiting for your input`。Stop hook 已经出过完成卡片，
///   60 秒后这条通知再出一张，正是「对话结束后又响一次」的根因。
///   Qoder / Trae 也会在每轮回复结束时发 `idle_prompt`，语义同样是重复完成通知。
///
/// 证据：宿主 CLI `codebuddy-lite-wb.mjs` 的 `resetIdleTimer` / `executeNotificationHooks`
/// 与本机 gui.log 中成对的「completed → 60s → notify」时间序列。
const IGNORED_NOTIFICATIONS: &[&str] = &["auth_success", "idle_prompt"];

fn is_abnormal_stop(payload: &Value) -> bool {
    let Some(reason) = pick(payload, &["stop_reason", "stopReason", "final_stop_reason"]) else {
        return false;
    };
    matches!(
        reason.trim().to_ascii_lowercase().as_str(),
        "interrupted" | "error" | "cancelled" | "canceled" | "aborted" | "failed"
    )
}

const MAX_CONFIRM_TOOL_CHARS: usize = 64;
const MAX_CONFIRM_PARAM_CHARS: usize = 80;
const MAX_CONFIRM_PARAMS: usize = 3;
const MAX_CONFIRM_REASON_CHARS: usize = 60;

/// 待确认卡片的工具确认说明（1.3 第 8 条）：PermissionRequest 类负载没有现成
/// 文案（message/reason）时，由工具名 + tool_input 组出「要做什么＋关键参数」，
/// 不再只报工具名。各家 hook 的参数字段名不一，按常见候选逐个认领，能认出几个
/// 说几个；一个关键参数都认不出时返回 None，由调用方沿用「工具 X 请求确认」的
/// 现状口径。tool_input 里助手自己写的 description（如 Bash 的理由）括在末尾。
fn tool_request_message(tool: Option<&str>, tool_input: Option<&Value>) -> Option<String> {
    let tool = tool.map(|t| util::truncate(&util::clean_text(t), MAX_CONFIRM_TOOL_CHARS))?;
    if tool.is_empty() {
        return None;
    }
    let mut params: Vec<String> = Vec::new();
    let mut reason = String::new();
    match tool_input {
        Some(Value::String(text)) => {
            // 少数宿主把参数直接放成一段文字：照抄为关键参数。
            let text = util::clean_text(text);
            if !text.is_empty() {
                params.push(util::truncate(&text, MAX_CONFIRM_PARAM_CHARS));
            }
        }
        Some(Value::Object(map)) => {
            // 按常见程度认领：命令、文件路径、网址、检索式；先截断再去重，避免长值绕过去重。
            for key in [
                "command",
                "file_path",
                "filePath",
                "path",
                "file",
                "url",
                "pattern",
                "query",
            ] {
                if params.len() >= MAX_CONFIRM_PARAMS {
                    break;
                }
                if let Some(value) = map.get(key).and_then(|v| v.as_str()) {
                    let value = util::clean_text(value);
                    if !value.is_empty() {
                        let truncated = util::truncate(&value, MAX_CONFIRM_PARAM_CHARS);
                        if !params.contains(&truncated) {
                            params.push(truncated);
                        }
                    }
                }
            }
            // 助手给出的理由（如 Bash 的 description）。
            if let Some(text) = map.get("description").and_then(|v| v.as_str()) {
                reason = util::truncate(&util::clean_text(text), MAX_CONFIRM_REASON_CHARS);
            }
        }
        _ => {}
    }
    if params.is_empty() && reason.is_empty() {
        return None;
    }
    let mut message = format!("工具 {tool} 请求确认");
    if !params.is_empty() {
        message.push_str(&format!("：{}", params.join("，")));
    }
    // 理由与关键参数同文（助手拿命令本身当说明）时不重复展示。
    if !reason.is_empty() && !params.contains(&reason) {
        message.push_str(&format!("（{reason}）"));
    }
    Some(message)
}

/// 工具确认的结构化拆传（第 2 波）：与 [`tool_request_message`] 同一套认领
/// 口径（常见键名逐个认领、先截断再去重、限制字段长度与个数），把工具名 /
/// 关键参数 / 理由打包成可选字段随事件带给桌面端，供按当前语言现场重拼
/// 五语句式。认不出任何内容时返回 None（老数据形态，保底显示原 message）。
fn structured_tool_confirm(
    tool: Option<&str>,
    tool_input: Option<&Value>,
) -> Option<crate::i18n::ToolConfirm> {
    let mut confirm = crate::i18n::ToolConfirm {
        tool: tool
            .map(util::clean_text)
            .filter(|t| !t.is_empty())
            .map(|t| util::truncate(&t, MAX_CONFIRM_TOOL_CHARS)),
        ..crate::i18n::ToolConfirm::default()
    };
    match tool_input {
        Some(Value::String(text)) => {
            let text = util::clean_text(text);
            if !text.is_empty() {
                confirm
                    .params
                    .push(util::truncate(&text, MAX_CONFIRM_PARAM_CHARS));
            }
        }
        Some(Value::Object(map)) => {
            // 与 tool_request_message 同一认领顺序：命令、文件路径、网址、检索式。
            for key in [
                "command",
                "file_path",
                "filePath",
                "path",
                "file",
                "url",
                "pattern",
                "query",
            ] {
                if confirm.params.len() >= MAX_CONFIRM_PARAMS {
                    break;
                }
                if let Some(value) = map.get(key).and_then(|v| v.as_str()) {
                    let value = util::clean_text(value);
                    if !value.is_empty() {
                        let truncated = util::truncate(&value, MAX_CONFIRM_PARAM_CHARS);
                        if !confirm.params.contains(&truncated) {
                            confirm.params.push(truncated);
                        }
                    }
                }
            }
            if let Some(text) = map.get("description").and_then(|v| v.as_str()) {
                let text = util::clean_text(text);
                if !text.is_empty() {
                    confirm.reason = Some(util::truncate(&text, MAX_CONFIRM_REASON_CHARS));
                }
            }
        }
        _ => {}
    }
    if confirm.is_empty() {
        return None;
    }
    Some(confirm)
}

/// UserPromptSubmit → 标题线索。
/// 宿主注入的 system-reminder / task-notification 块不是用户提问，剥离后没有正文则不落盘。
pub fn map_prompt(payload: &Value) -> Option<PromptHint> {
    let raw = pick(
        payload,
        &[
            "prompt",
            "user_prompt",
            "userPrompt",
            "message",
            "text",
            "text_content",
        ],
    )?;
    let prompt = util::strip_system_blocks(raw);
    if prompt.trim().is_empty() {
        return None;
    }
    Some(PromptHint {
        session_id: session_id_of(payload).unwrap_or_default(),
        title: util::title_hint(&prompt, 40),
        cwd: cwd_of(payload).unwrap_or_default(),
    })
}

/// 其余 hook 事件 → 标准事件。
/// `cached`：该会话此前由 prompt 事件保存的标题线索，由调用方读取后传入。
pub fn map_event(
    agent: &str,
    hook_event: &str,
    payload: &Value,
    cached: Option<&SessionHint>,
) -> Option<Event> {
    let agent_norm = {
        let a = agent.trim().to_ascii_lowercase();
        if a.is_empty() {
            "generic".to_string()
        } else {
            a
        }
    };
    let hook_norm = hook_event.trim().to_ascii_lowercase();
    let agent = agent_norm.as_str();
    let session_id = session_id_of(payload);
    let cwd = cwd_of(payload);
    let transcript = owned(payload, &["transcript_path", "transcriptPath"]);
    let turn_id = owned(payload, &["turn_id", "turnId", "call_id", "tool_use_id"]);
    let cached_title = || {
        cached
            .map(|h| h.title.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let cached_cwd = || {
        cached
            .map(|h| h.cwd.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };

    match hook_norm.as_str() {
        "stop" => {
            // Stop hook 请求继续时模型还会接着跑，不能报「已完成」。
            if payload.get("stop_hook_active").and_then(|v| v.as_bool()) == Some(true) {
                return None;
            }
            let assistant = pick(payload, &["last_assistant_message", "lastAssistantMessage"]);
            let error_text = error_text_of(payload);
            let is_error_flag = payload.get("is_error").and_then(|v| v.as_bool()) == Some(true);
            // WorkBuddy 的 Stop 在限流、异常终止时同样会触发；
            // 这里把明确失败降级为临时 error，避免把 429 报成「已完成」。
            let failed = is_error_flag
                || error_text.is_some()
                || is_abnormal_stop(payload)
                || assistant.map(is_failure_text).unwrap_or(false);

            let title = pick(payload, &["title", "session_title", "thread_name"])
                .map(|s| util::title_hint(s, 40))
                .filter(|s| !s.trim().is_empty())
                .or_else(cached_title)
                .or_else(|| cwd.as_deref().map(util::project_name));
            let cwd = cwd.or_else(cached_cwd);

            let mut ev = Event::new(agent, if failed { "error" } else { "completed" }, "hook");
            ev.session_id = session_id;
            ev.turn_id = turn_id;
            ev.title_hint = title;
            ev.cwd = cwd;
            ev.transcript_path = transcript;
            ev.message = error_text
                .as_deref()
                .or(assistant)
                .map(|m| util::readable_excerpt(m, 200));
            if failed {
                ev.transient = Some(true);
            }
            ev.pid = Some(std::process::id());
            Some(ev)
        }
        "permission" => {
            // WorkBuddy / Qoder / Trae 的 Notification 事件覆盖多种通知类型；
            // 只有权限等待才是常驻的 needs_input，其余降级为自动收起的普通提醒。
            let hook_name = pick(payload, &["hook_event_name", "hookEventName"]);
            let is_notification =
                hook_name == Some("Notification") || payload.get("notification_type").is_some();
            let notice_type_norm =
                pick(payload, &["notification_type"]).map(|t| t.trim().to_ascii_lowercase());
            // 鉴权成功、空闲 60 秒后的 idle_prompt 等宿主内部事件与任务进展无关，
            // 出卡片就是误报；idle_prompt 与 Stop 的完成卡片重复，见常量处说明。
            let ignored = notice_type_norm
                .as_deref()
                .map(|t| IGNORED_NOTIFICATIONS.contains(&t))
                .unwrap_or(false);
            if is_notification && ignored {
                return None;
            }
            let generic_notification = hook_name == Some("Notification")
                && !matches!(
                    notice_type_norm.as_deref(),
                    None | Some(
                        "permission_prompt"
                            | "permission"
                            | "approval"
                            | "tool_confirm"
                            | "ask_user_question"
                            | "browser_interaction"
                            | "document_review"
                            | "elicitation"
                            | "elicitation_dialog"
                    )
                );
            if generic_notification {
                let mut ev = Event::new(agent, "notify", "hook");
                ev.session_id = session_id;
                ev.turn_id = turn_id;
                ev.title_hint = cached_title();
                ev.cwd = cwd.or_else(cached_cwd);
                ev.transcript_path = transcript;
                ev.message = pick(payload, &["message"]).map(|m| util::readable_excerpt(m, 200));
                ev.transient = Some(true);
                ev.pid = Some(std::process::id());
                return Some(ev);
            }

            let tool = pick(payload, &["tool_name", "toolName"]);
            // 待确认说明（1.3 第 8 条）：优先用各家现成的文案（助手自己的措辞）；
            // 没有文案时由工具名 + tool_input 组出「要做什么＋关键参数」，
            // 连工具名都没有才留空（与原行为一致）。
            let tool_input = payload
                .get("tool_input")
                .or_else(|| payload.get("toolInput"));
            let agent_wording = pick(payload, &["message", "reason", "display_reason"])
                .map(util::clean_text)
                .filter(|s| !s.is_empty());
            let message = agent_wording
                .clone()
                .or_else(|| tool_request_message(tool, tool_input))
                .or_else(|| tool.map(|t| format!("工具 {t} 请求确认")));
            let mut ev = Event::new(agent, "needs_input", "hook");
            ev.session_id = session_id;
            ev.turn_id = turn_id;
            ev.title_hint = cached_title();
            ev.cwd = cwd.or_else(cached_cwd);
            ev.transcript_path = transcript;
            ev.message = message.map(|m| util::truncate(&m, 200));
            // 工具确认结构化拆传（第 2 波）：说明是拼句或工具名兜底（没用助手
            // 措辞）时，把工具名 / 关键参数 / 理由以可选字段一并带上，桌面端
            // 按当前语言现场重拼五语句式；message 本身保持简中默认文案逐字
            // 不变。助手自己给了措辞时不带结构——展示端保底显示原 message，
            // 「助手措辞优先」的既有优先级各语言下都不变。
            ev.tool_confirm = if agent_wording.is_some() {
                None
            } else {
                structured_tool_confirm(tool, tool_input)
            };
            ev.pid = Some(std::process::id());
            Some(ev)
        }
        // 工具执行失败 / 轮次异常：过程性告警，弹完自动收起，不常驻等人确认。
        "error" => {
            let mut ev = Event::new(agent, "error", "hook");
            ev.session_id = session_id;
            ev.turn_id = turn_id;
            ev.cwd = cwd.or_else(cached_cwd);
            ev.transcript_path = transcript;
            ev.title_hint = pick(payload, &["title"])
                .map(|m| util::title_hint(m, 40))
                .filter(|s| !s.trim().is_empty())
                .or_else(cached_title)
                .or_else(|| {
                    pick(payload, &["message"])
                        .map(|m| util::title_hint(m, 40))
                        .filter(|s| !s.trim().is_empty())
                });
            ev.message = pick(payload, &["message", "display_reason"])
                .map(str::to_string)
                .or_else(|| error_text_of(payload))
                .map(|m| util::readable_excerpt(&m, 200));
            ev.transient = Some(true);
            ev.pid = Some(std::process::id());
            Some(ev)
        }
        other => {
            let mut ev = Event::new(agent, "notify", "hook");
            ev.session_id = session_id;
            ev.turn_id = turn_id;
            ev.cwd = cwd.or_else(cached_cwd);
            ev.transcript_path = transcript;
            ev.title_hint = cached_title();
            ev.message = pick(payload, &["message"]).map(|m| util::readable_excerpt(m, 200));
            ev.pid = Some(std::process::id());
            let _ = other;
            Some(ev)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn hint() -> SessionHint {
        SessionHint {
            session_id: "s1".into(),
            title: "重构登录模块".into(),
            cwd: r"E:\work\proj".into(),
            updated_at: "2026-01-01T00:00:00+08:00".into(),
        }
    }

    #[test]
    fn prompt_hint_extracts_fields() {
        let payload = json!({
            "session_id": "abc", "cwd": "E:/work/x", "prompt": "#  优化首页性能  "
        });
        let h = map_prompt(&payload).unwrap();
        assert_eq!(h.session_id, "abc");
        assert_eq!(h.title, "优化首页性能");
        assert_eq!(h.cwd, "E:/work/x");
    }

    #[test]
    fn prompt_without_prompt_returns_none() {
        assert!(map_prompt(&json!({"session_id": "abc"})).is_none());
    }

    #[test]
    fn prompt_with_only_system_blocks_returns_none() {
        let payload = json!({
            "session_id": "s1",
            "prompt": "<task-notification><task-id>HxYazF</task-id>后台任务已完成</task-notification>"
        });
        assert!(map_prompt(&payload).is_none());
    }

    #[test]
    fn prompt_strips_system_reminder_but_keeps_question() {
        let payload = json!({
            "session_id": "s1",
            "cwd": "E:/work/proj",
            "prompt": "<system-reminder>内部上下文</system-reminder>请检查登录模块"
        });
        let h = map_prompt(&payload).unwrap();
        assert_eq!(h.title, "请检查登录模块");
    }

    #[test]
    fn stop_prefers_payload_title_then_cache() {
        let cached = hint();
        let ev = map_event(
            "zcode",
            "stop",
            &json!({"session_id": "s1", "cwd": "E:/work/proj-x"}),
            Some(&cached),
        )
        .unwrap();
        assert_eq!(ev.event, "completed");
        assert_eq!(ev.title_hint.as_deref(), Some("重构登录模块"));
        assert_eq!(ev.cwd.as_deref(), Some("E:/work/proj-x"));

        let ev = map_event("zcode", "stop", &json!({"cwd": "E:/work/proj-x"}), None).unwrap();
        assert_eq!(ev.title_hint.as_deref(), Some("proj-x"));
    }

    #[test]
    fn stop_hook_active_suppresses_premature_completion() {
        let payload = json!({
            "session_id": "s1",
            "cwd": "E:/work/proj-x",
            "hook_event_name": "Stop",
            "stop_hook_active": true
        });
        assert!(map_event("workbuddy", "stop", &payload, None).is_none());
    }

    #[test]
    fn workbuddy_rate_limit_stop_maps_to_transient_error() {
        let payload = json!({
            "session_id": "a6b0c4d1",
            "cwd": "E:/work/proj-x",
            "hook_event_name": "Stop",
            "last_assistant_message": "429 您的使用量已超出频率限制，将在 12:35 重置"
        });
        let ev = map_event("workbuddy", "stop", &payload, Some(&hint())).unwrap();
        assert_eq!(ev.event, "error");
        assert_eq!(ev.transient, Some(true));
        assert_eq!(ev.title_hint.as_deref(), Some("重构登录模块"));
        assert!(ev
            .message
            .as_deref()
            .unwrap_or_default()
            .contains("频率限制"));
    }

    #[test]
    fn abnormal_stop_reason_maps_to_error() {
        let payload = json!({
            "session_id": "s1",
            "stop_reason": "interrupted",
            "last_assistant_message": "已暂停"
        });
        let ev = map_event("workbuddy", "stop", &payload, None).unwrap();
        assert_eq!(ev.event, "error");
    }

    #[test]
    fn markdown_message_becomes_readable_excerpt() {
        let payload = json!({
            "session_id": "s1",
            "last_assistant_message": "| # | 结果 |\n|---|---|\n| 1 | `已修复` |"
        });
        let ev = map_event("workbuddy", "stop", &payload, None).unwrap();
        let msg = ev.message.as_deref().unwrap_or_default();
        assert!(!msg.contains('|'));
        assert!(msg.contains("已修复"));
    }

    #[test]
    fn workbuddy_generic_notification_is_not_a_permanent_card() {
        let payload = json!({
            "session_id": "s1",
            "hook_event_name": "Notification",
            "notification_type": "info",
            "message": "后台索引已更新"
        });
        let ev = map_event("workbuddy", "permission", &payload, None).unwrap();
        assert_eq!(ev.event, "notify");
        assert_eq!(ev.transient, Some(true));
    }

    #[test]
    fn workbuddy_auth_success_notification_is_dropped() {
        // 每轮开工前 WorkBuddy 都会因鉴权成功触发 Notification(auth_success)，
        // 它不是用户要处理的事，必须一条提醒都不发。
        let payload = json!({
            "session_id": "s1",
            "hook_event_name": "Notification",
            "notification_type": "auth_success",
            "message": "auth_success: Full-champion",
            "title": "WorkBuddy"
        });
        assert!(map_event("workbuddy", "permission", &payload, Some(&hint())).is_none());
    }

    #[test]
    fn workbuddy_idle_prompt_notification_is_dropped() {
        // 宿主在助手 idle 60 秒后发 idle_prompt，正文固定；
        // Stop 已完成卡片，这条必须一条提醒都不发，否则「结束后 60 秒又响一次」。
        let payload = json!({
            "session_id": "s1",
            "cwd": "E:/work/proj",
            "hook_event_name": "Notification",
            "notification_type": "idle_prompt",
            "message": "CodeBuddy is waiting for your input",
            "title": "WorkBuddy"
        });
        assert!(map_event("workbuddy", "permission", &payload, Some(&hint())).is_none());
    }

    #[test]
    fn idle_prompt_is_dropped_for_every_agent() {
        // 不是 WorkBuddy 独有：Qoder / Trae 每轮结束也会发，统一在映射层拦掉。
        for agent in [
            "workbuddy",
            "qodercn",
            "trae",
            "zcode",
            "claudecode",
            "codex",
        ] {
            let payload = json!({
                "session_id": "s1",
                "hook_event_name": "Notification",
                "notification_type": "idle_prompt",
                "message": "CodeBuddy is waiting for your input"
            });
            assert!(
                map_event(agent, "permission", &payload, None).is_none(),
                "{agent} 的 idle_prompt 应被丢弃"
            );
        }
    }

    #[test]
    fn qoder_notification_types_needing_user_are_permanent() {
        // Qoder 的 Notification 自带 notification_type（见 0.5.12 worker runtime）：
        // permission_prompt 对应工具确认，elicitation_dialog 对应表单/提问对话框。
        for kind in ["permission_prompt", "elicitation_dialog"] {
            let payload = json!({
                "session_id": "s1",
                "hook_event_name": "Notification",
                "notification_type": kind,
                "message": "Tool Bash requires confirmation",
                "title": "Qoder CN"
            });
            let ev = map_event("qodercn", "permission", &payload, None).unwrap();
            assert_eq!(ev.event, "needs_input", "类型 {kind} 应常驻等确认");
            assert_eq!(ev.transient, None);
        }
    }

    #[test]
    fn qoder_idle_prompt_notification_is_dropped() {
        // Qoder 每轮回复结束进入 idle 时会发 idle_prompt（“finished responding”），
        // 与 Stop 的完成卡片重复；只对 qodercn 丢弃，避免影响其他智能体。
        let payload = json!({
            "session_id": "s1",
            "hook_event_name": "Notification",
            "notification_type": "idle_prompt",
            "message": "Qoder finished responding.",
            "title": "Qoder CN"
        });
        assert!(map_event("qodercn", "permission", &payload, Some(&hint())).is_none());
    }

    #[test]
    fn permission_falls_back_to_tool_name() {
        let ev = map_event(
            "zcode",
            "permission",
            &json!({"session_id": "s1", "tool_name": "Bash"}),
            None,
        )
        .unwrap();
        assert_eq!(ev.event, "needs_input");
        assert_eq!(ev.message.as_deref(), Some("工具 Bash 请求确认"));
    }

    // ---------------- 待确认说明带参数（1.3 第 8 条） ----------------

    #[test]
    fn tool_request_message_composes_command_and_description() {
        let input = json!({"command": "cargo test", "description": "跑测试"});
        assert_eq!(
            tool_request_message(Some("Bash"), Some(&input)),
            Some("工具 Bash 请求确认：cargo test（跑测试）".into()),
            "命令做参数、description 做理由，组出一句完整说明"
        );
        // 只有命令没有理由：只带参数。
        let input = json!({"command": "cargo build --release"});
        assert_eq!(
            tool_request_message(Some("Bash"), Some(&input)),
            Some("工具 Bash 请求确认：cargo build --release".into())
        );
        // 文件工具：带路径。
        let input = json!({"file_path": "E:\\work\\demo\\src\\main.rs"});
        assert_eq!(
            tool_request_message(Some("Edit"), Some(&input)),
            Some("工具 Edit 请求确认：E:\\work\\demo\\src\\main.rs".into())
        );
    }

    #[test]
    fn tool_request_message_without_usable_input_falls_back() {
        // 没有 tool_input：沿用「工具 X 请求确认」的现状口径。
        assert_eq!(tool_request_message(Some("Bash"), None), None);
        // tool_input 里只有认不出的键（如整段代码 diff）：不硬凑，退回现状口径。
        let input = json!({"old_string": "a", "new_string": "b", "timeout": 30});
        assert_eq!(tool_request_message(Some("Edit"), Some(&input)), None);
        // 键值全是空白：同样退回。
        let input = json!({"command": "   "});
        assert_eq!(tool_request_message(Some("Bash"), Some(&input)), None);
        // 连工具名都没有：不出说明。
        let input = json!({"command": "ls"});
        assert_eq!(tool_request_message(None, Some(&input)), None);
    }

    #[test]
    fn tool_request_message_handles_string_input_and_dedupes() {
        // 少数宿主把参数放成一段文字：照抄为关键参数。
        assert_eq!(
            tool_request_message(Some("Run"), Some(&json!("rm -rf build"))),
            Some("工具 Run 请求确认：rm -rf build".into())
        );
        // 命令与理由同文时不重复展示。
        let input = json!({"command": "跑测试", "description": "跑测试"});
        assert_eq!(
            tool_request_message(Some("Bash"), Some(&input)),
            Some("工具 Bash 请求确认：跑测试".into())
        );
    }

    #[test]
    fn permission_message_prefers_agent_wording_over_composed() {
        // 助手自己的措辞与 tool_input 同时在时，优先用助手的原话（现状优先级不变）。
        let ev = map_event(
            "zcode",
            "permission",
            &json!({
                "session_id": "s1",
                "tool_name": "Bash",
                "tool_input": {"command": "cargo test"},
                "message": "需要运行测试来验证修复"
            }),
            None,
        )
        .unwrap();
        assert_eq!(ev.message.as_deref(), Some("需要运行测试来验证修复"));
    }

    #[test]
    fn permission_tool_input_camel_case_is_recognized() {
        // camelCase 键名（toolInput / filePath）同样认领。
        let ev = map_event(
            "zcode",
            "permission",
            &json!({
                "session_id": "s1",
                "toolName": "Edit",
                "toolInput": {"filePath": "src/main.rs"}
            }),
            None,
        )
        .unwrap();
        assert_eq!(
            ev.message.as_deref(),
            Some("工具 Edit 请求确认：src/main.rs")
        );
    }

    #[test]
    fn error_is_transient_and_uses_error_field() {
        let ev = map_event(
            "zcode",
            "error",
            &json!({"session_id": "s1", "tool_name": "Edit", "error": "文件被占用"}),
            Some(&hint()),
        )
        .unwrap();
        assert_eq!(ev.event, "error");
        assert_eq!(ev.transient, Some(true));
        assert_eq!(ev.message.as_deref(), Some("文件被占用"));
        assert_eq!(ev.title_hint.as_deref(), Some("重构登录模块"));
    }

    #[test]
    fn unknown_event_maps_to_notify() {
        let ev = map_event(
            "zcode",
            "whatever",
            &json!({"session_id": "s1", "message": "hi"}),
            None,
        )
        .unwrap();
        assert_eq!(ev.event, "notify");
    }

    #[test]
    fn trae_stop_uses_hook_payload() {
        // Trae 的 Stop payload（官方文档）：session_id / cwd / hook_event_name /
        // stop_hook_active / loop_count / last_assistant_message。
        let payload = json!({
            "session_id": "6afa6483a6785b02f190d3e9",
            "cwd": "E:\\project\\code\\agentbell",
            "hook_event_name": "Stop",
            "stop_hook_active": false,
            "loop_count": 0,
            "last_assistant_message": "已修复登录模块并跑通测试"
        });
        let ev = map_event("trae", "stop", &payload, None).unwrap();
        assert_eq!(ev.event, "completed");
        assert_eq!(ev.session_id.as_deref(), Some("6afa6483a6785b02f190d3e9"));
        assert_eq!(ev.cwd.as_deref(), Some("E:\\project\\code\\agentbell"));
        assert!(ev
            .message
            .as_deref()
            .unwrap_or_default()
            .contains("登录模块"));
        assert_eq!(ev.title_hint.as_deref(), Some("agentbell"));
    }

    #[test]
    fn trae_idle_prompt_notification_is_dropped() {
        // Trae 的任务完成会同时触发 Stop 与 Notification(idle_prompt)，
        // 后者只保留 Stop 那一张完成卡片。
        let payload = json!({
            "session_id": "s1",
            "cwd": "E:/work/proj",
            "hook_event_name": "Notification",
            "notification_type": "idle_prompt",
            "message": "智能体已完成任务"
        });
        assert!(map_event("trae", "permission", &payload, None).is_none());
    }

    #[test]
    fn trae_permission_prompt_notification_needs_input() {
        let payload = json!({
            "session_id": "s1",
            "cwd": "E:/work/proj",
            "hook_event_name": "Notification",
            "notification_type": "permission_prompt",
            "message": "RunCommand 等待确认",
            "tool_use_id": "toolu_1"
        });
        let ev = map_event("trae", "permission", &payload, None).unwrap();
        assert_eq!(ev.event, "needs_input");
        assert_eq!(ev.transient, None);
        assert_eq!(ev.message.as_deref(), Some("RunCommand 等待确认"));
    }

    #[test]
    fn trae_stop_uses_workspace_roots() {
        // Trae 的 hook 负载没有 cwd，工作区在 workspace_roots 数组里。
        let payload = json!({
            "hook_event_name": "Stop",
            "workspace_roots": ["E:\\project\\code\\agentbell"],
            "stop_hook_active": false,
            "last_assistant_message": "已修复登录模块并跑通测试"
        });
        let ev = map_event("trae", "stop", &payload, None).unwrap();
        assert_eq!(ev.cwd.as_deref(), Some("E:\\project\\code\\agentbell"));
        assert_eq!(ev.title_hint.as_deref(), Some("agentbell"));
    }

    #[test]
    fn trae_prompt_uses_text_content_and_workspace_roots() {
        let payload = json!({
            "hook_event_name": "UserPromptSubmit",
            "workspace_roots": ["E:\\project\\code\\agentbell"],
            "text_content": "把 Trae 的通知类型补全"
        });
        let hint = map_prompt(&payload).unwrap();
        assert_eq!(hint.cwd, "E:\\project\\code\\agentbell");
        assert_eq!(hint.title, "把 Trae 的通知类型补全");
    }

    #[test]
    fn trae_ask_user_question_notification_needs_input() {
        // Trae 除了 permission_prompt，还会发 ask_user_question 等交互类型。
        let payload = json!({
            "hook_event_name": "Notification",
            "workspace_roots": ["E:/work/proj"],
            "notification_type": "ask_user_question",
            "tool_name": "AskUserQuestion"
        });
        let ev = map_event("trae", "permission", &payload, None).unwrap();
        assert_eq!(ev.event, "needs_input");
        assert_eq!(ev.transient, None);
        assert_eq!(ev.cwd.as_deref(), Some("E:/work/proj"));
        assert_eq!(ev.message.as_deref(), Some("工具 AskUserQuestion 请求确认"));
    }

    #[test]
    fn trae_tool_confirm_notification_needs_input() {
        let payload = json!({
            "hook_event_name": "Notification",
            "notification_type": "tool_confirm",
            "message": "命令等待确认"
        });
        let ev = map_event("trae", "permission", &payload, None).unwrap();
        assert_eq!(ev.event, "needs_input");
    }

    #[test]
    fn transient_field_is_omitted_when_none() {
        let ev = map_event("zcode", "stop", &json!({}), None).unwrap();
        let text = serde_json::to_string(&ev).unwrap();
        assert!(!text.contains("transient"));
    }

    // ---------------- 工具确认结构化拆传（第 2 波三语） ----------------

    /// 拼句说明时随事件带上结构：工具名、关键参数与理由逐项对应 message，
    /// 桌面端据此按当前语言现场重拼。
    #[test]
    fn permission_composed_message_carries_structured_confirm() {
        let ev = map_event(
            "zcode",
            "permission",
            &json!({
                "session_id": "s1",
                "tool_name": "Bash",
                "tool_input": {"command": "cargo test", "description": "跑测试"}
            }),
            None,
        )
        .unwrap();
        assert_eq!(
            ev.message.as_deref(),
            Some("工具 Bash 请求确认：cargo test（跑测试）")
        );
        let confirm = ev.tool_confirm.expect("拼句说明应带结构化字段");
        assert_eq!(confirm.tool.as_deref(), Some("Bash"));
        assert_eq!(confirm.params, vec!["cargo test".to_string()]);
        assert_eq!(confirm.reason.as_deref(), Some("跑测试"));
        // 结构化字段重拼出的英文句式：原文（命令与理由）原样拼入不翻译。
        assert_eq!(
            crate::i18n::localize_message(
                crate::i18n::Lang::En,
                ev.message.as_deref().unwrap(),
                Some(&confirm)
            ),
            "Tool Bash needs your confirmation: cargo test (跑测试)"
        );
    }

    /// 助手自己给了措辞时不带结构：展示端保底显示原 message，
    /// 「助手措辞优先」的既有优先级不因多语言改变。
    #[test]
    fn permission_agent_wording_has_no_structured_confirm() {
        let ev = map_event(
            "zcode",
            "permission",
            &json!({
                "session_id": "s1",
                "tool_name": "Bash",
                "tool_input": {"command": "cargo test"},
                "message": "需要运行测试来验证修复"
            }),
            None,
        )
        .unwrap();
        assert_eq!(ev.message.as_deref(), Some("需要运行测试来验证修复"));
        assert!(ev.tool_confirm.is_none(), "助手措辞场合不带结构化字段");
    }

    /// 连工具名都没有的兜底「工具 X 请求确认」不带结构（无内容可拆）；
    /// 只有工具名时结构化字段也只带工具名。
    #[test]
    fn permission_bare_tool_name_carries_tool_only_struct() {
        let ev = map_event(
            "zcode",
            "permission",
            &json!({"session_id": "s1", "tool_name": "Bash"}),
            None,
        )
        .unwrap();
        assert_eq!(ev.message.as_deref(), Some("工具 Bash 请求确认"));
        let confirm = ev.tool_confirm.expect("工具名兜底也应带结构化字段");
        assert_eq!(confirm.tool.as_deref(), Some("Bash"));
        assert!(confirm.params.is_empty() && confirm.reason.is_none());
    }

    #[test]
    fn map_event_normalizes_agent_hook_and_notification_type_case() {
        let ignored = map_event(
            " WorkBuddy ",
            " Permission ",
            &json!({
                "session_id": "s1",
                "hook_event_name": "Notification",
                "notification_type": "Idle_Prompt",
                "message": "waiting",
            }),
            None,
        );
        assert!(ignored.is_none());

        let ev = map_event(
            " Codex ",
            " Stop ",
            &json!({ "session_id": "s2", "cwd": "E:/work/demo" }),
            None,
        )
        .unwrap();
        assert_eq!(ev.agent, "codex");
        assert_eq!(ev.event, "completed");
    }
}
