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

/// 模型回复中明确表示「这不是成功完成」的强特征。
/// 只收录高置信度标记，避免把正常讨论里出现的「失败」二字误判成错误。
const FAILURE_MARKERS: &[&str] = &[
    "使用量已超出",
    "频率限制",
    "超出配额",
    "请求配额",
    "rate limit",
    "rate_limit",
    "quota exceeded",
    "overloaded",
    "请求超时",
    "timed out",
    "连接失败",
    "网络错误",
    "econnreset",
    "服务暂不可用",
    "internal server error",
];

fn is_failure_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    FAILURE_MARKERS.iter().any(|m| lower.contains(m))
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
    matches!(
        pick(payload, &["stop_reason", "stopReason", "final_stop_reason"]),
        Some("interrupted" | "error" | "cancelled" | "aborted" | "failed")
    )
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
    let session_id = session_id_of(payload);
    let cwd = cwd_of(payload);
    let transcript = owned(payload, &["transcript_path", "transcriptPath"]);

    match hook_event {
        "stop" => {
            // Stop hook 请求继续时模型还会接着跑，不能报「已完成」。
            if payload
                .get("stop_hook_active")
                .and_then(|v| v.as_bool())
                == Some(true)
            {
                return None;
            }
            let assistant = pick(payload, &["last_assistant_message", "lastAssistantMessage"]);
            let error_text = pick(payload, &["error", "error_details"]);
            // WorkBuddy 的 Stop 在限流、异常终止时同样会触发；
            // 这里把明确失败降级为临时 error，避免把 429 报成「已完成」。
            let failed = error_text.is_some()
                || is_abnormal_stop(payload)
                || assistant.map(is_failure_text).unwrap_or(false);

            let title = pick(payload, &["title", "session_title", "thread_name"])
                .map(|s| util::title_hint(s, 40))
                .filter(|s| !s.trim().is_empty())
                .or_else(|| cached.map(|h| h.title.clone()))
                .or_else(|| cwd.as_deref().map(util::project_name));
            let cwd = cwd.or_else(|| cached.map(|h| h.cwd.clone()));

            let mut ev = Event::new(
                agent,
                if failed { "error" } else { "completed" },
                "hook",
            );
            ev.session_id = session_id;
            ev.title_hint = title;
            ev.cwd = cwd;
            ev.transcript_path = transcript;
            ev.message = error_text
                .or(assistant)
                .map(|m| util::readable_excerpt(m, 200));
            if failed {
                ev.transient = Some(true);
            }
            ev.pid = Some(std::process::id());
            Some(ev)
        }
        "permission" => {
            // WorkBuddy 的 Notification 事件覆盖多种通知类型；
            // 只有权限等待才是常驻的 needs_input，其余降级为自动收起的普通提醒。
            let is_notification = pick(payload, &["hook_event_name"]) == Some("Notification");
            let notice_type = pick(payload, &["notification_type"]);
            // 鉴权成功、空闲 60 秒后的 idle_prompt 等宿主内部事件与任务进展无关，
            // 出卡片就是误报；idle_prompt 与 Stop 的完成卡片重复，见常量处说明。
            let ignored = notice_type
                .map(|t| IGNORED_NOTIFICATIONS.contains(&t))
                .unwrap_or(false);
            if is_notification && ignored {
                return None;
            }
            let generic_notification = is_notification
                && !matches!(
                    notice_type,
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
                ev.title_hint = cached.map(|h| h.title.clone());
                ev.cwd = cwd.or_else(|| cached.map(|h| h.cwd.clone()));
                ev.transcript_path = transcript;
                ev.message = pick(payload, &["message"]).map(|m| util::readable_excerpt(m, 200));
                ev.transient = Some(true);
                ev.pid = Some(std::process::id());
                return Some(ev);
            }

            let tool = pick(payload, &["tool_name", "toolName"]);
            let message = pick(payload, &["message", "reason", "display_reason"])
                .map(util::clean_text)
                .or_else(|| tool.map(|t| format!("工具 {t} 请求确认")));
            let mut ev = Event::new(agent, "needs_input", "hook");
            ev.session_id = session_id;
            ev.title_hint = cached.map(|h| h.title.clone());
            ev.cwd = cwd.or_else(|| cached.map(|h| h.cwd.clone()));
            ev.transcript_path = transcript;
            ev.message = message.map(|m| util::truncate(&m, 200));
            ev.pid = Some(std::process::id());
            Some(ev)
        }
        // 工具执行失败 / 轮次异常：过程性告警，弹完自动收起，不常驻等人确认。
        "error" => {
            let mut ev = Event::new(agent, "error", "hook");
            ev.session_id = session_id;
            ev.cwd = cwd.or_else(|| cached.map(|h| h.cwd.clone()));
            ev.transcript_path = transcript;
            ev.title_hint = pick(payload, &["title", "message"])
                .map(|m| util::title_hint(m, 40))
                .filter(|s| !s.trim().is_empty())
                .or_else(|| cached.map(|h| h.title.clone()));
            ev.message = pick(payload, &["message", "error", "display_reason"])
                .map(|m| util::readable_excerpt(m, 200));
            ev.transient = Some(true);
            ev.pid = Some(std::process::id());
            Some(ev)
        }
        other => {
            let mut ev = Event::new(agent, "notify", "hook");
            ev.session_id = session_id;
            ev.cwd = cwd;
            ev.transcript_path = transcript;
            ev.title_hint = cached.map(|h| h.title.clone());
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
        assert!(ev.message.as_deref().unwrap_or_default().contains("频率限制"));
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
        for agent in ["workbuddy", "qodercn", "trae", "zcode", "claudecode", "codex"] {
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
        assert!(ev.message.as_deref().unwrap_or_default().contains("登录模块"));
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
}
