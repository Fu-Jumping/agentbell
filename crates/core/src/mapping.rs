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

/// UserPromptSubmit → 标题线索。拿不到 prompt 正文时返回 None（不落盘）。
pub fn map_prompt(payload: &Value) -> Option<PromptHint> {
    let prompt = pick(
        payload,
        &["prompt", "user_prompt", "userPrompt", "message", "text"],
    )?;
    Some(PromptHint {
        session_id: session_id_of(payload).unwrap_or_default(),
        title: util::title_hint(prompt, 40),
        cwd: owned(payload, &["cwd", "workspace", "working_directory", "workingDirectory"])
            .unwrap_or_default(),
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
    let cwd = owned(payload, &["cwd", "workspace", "working_directory", "workingDirectory"]);
    let transcript =
        owned(payload, &["transcript_path", "transcriptPath"]);

    match hook_event {
        "stop" => {
            let title = pick(payload, &["title", "session_title", "thread_name"])
                .map(|s| util::title_hint(s, 40))
                .or_else(|| cached.map(|h| h.title.clone()))
                .or_else(|| cwd.as_deref().map(util::project_name));
            let cwd = cwd.or_else(|| cached.map(|h| h.cwd.clone()));
            let mut ev = Event::new(agent, "completed", "hook");
            ev.session_id = session_id;
            ev.title_hint = title;
            ev.cwd = cwd;
            ev.transcript_path = transcript;
            ev.message = pick(payload, &["last_assistant_message", "lastAssistantMessage"])
                .map(|m| util::truncate(&util::clean_text(m), 200));
            ev.pid = Some(std::process::id());
            Some(ev)
        }
        "permission" => {
            let tool = pick(payload, &["tool_name", "toolName"]);
            let message = pick(payload, &["message", "reason", "display_reason"])
                .map(util::clean_text)
                .or_else(|| tool.map(|t| format!("工具 {t} 请求确认")));
            let mut ev = Event::new(agent, "needs_input", "hook");
            ev.session_id = session_id;
            ev.title_hint = cached.map(|h| h.title.clone());
            ev.cwd = cwd.or_else(|| cached.map(|h| h.cwd.clone()));
            ev.message = message.map(|m| util::truncate(&m, 200));
            ev.pid = Some(std::process::id());
            Some(ev)
        }
        // 当前唯一的 error 来源是工具执行失败（PostToolUseFailure / Notification）：
        // 属于过程性告警，弹完自动收起，不常驻等人确认。
        "error" => {
            let mut ev = Event::new(agent, "error", "hook");
            ev.session_id = session_id;
            ev.cwd = cwd.or_else(|| cached.map(|h| h.cwd.clone()));
            ev.title_hint = pick(payload, &["title", "message"])
                .map(|m| util::title_hint(m, 40))
                .or_else(|| cached.map(|h| h.title.clone()));
            ev.message = pick(payload, &["message", "error", "display_reason"])
                .map(|m| util::truncate(&util::clean_text(m), 200));
            ev.transient = Some(true);
            ev.pid = Some(std::process::id());
            Some(ev)
        }
        other => {
            let mut ev = Event::new(agent, "notify", "hook");
            ev.session_id = session_id;
            ev.cwd = cwd;
            ev.title_hint = cached.map(|h| h.title.clone());
            ev.message = pick(payload, &["message"]).map(|m| util::truncate(m, 200));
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
    fn stop_prefers_payload_title_then_cache() {
        let cached = hint();
        // 有缓存：标题取缓存里的对话标题（比项目名更贴切）。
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

        // 无缓存：标题回退为项目名（路径最后一段）。
        let ev = map_event("zcode", "stop", &json!({"cwd": "E:/work/proj-x"}), None).unwrap();
        assert_eq!(ev.title_hint.as_deref(), Some("proj-x"));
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
    fn transient_field_is_omitted_when_none() {
        let ev = map_event("zcode", "stop", &json!({}), None).unwrap();
        let text = serde_json::to_string(&ev).unwrap();
        assert!(!text.contains("transient"));
    }
}
