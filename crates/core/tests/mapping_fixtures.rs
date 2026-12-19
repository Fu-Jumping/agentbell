//! 用 fixtures 里的 hook payload 样本验证映射。
//! zcode / claudecode 样本基于 Claude Code 家族文档化的字段结构；
//! workbuddy 样本取自本机 WorkBuddy CLI 的 hook payload 构造与真实 spool 事件。
//! 真机抓取（install --agent zcode --dump-stdin）确认后如有出入，先改 fixture 再改映射。

use agentbell_core::mapping::{map_event, map_prompt};
use serde_json::Value;
use std::path::PathBuf;

fn fixture(rel: &str) -> Value {
    let path: PathBuf = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join(rel);
    let raw = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("读取 {} 失败：{e}", path.display()));
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{} 不是合法 JSON：{e}", path.display()))
}

#[test]
fn zcode_prompt_fixture_maps_to_hint() {
    let hint = map_prompt(&fixture("zcode/prompt.json")).unwrap();
    assert_eq!(hint.session_id, "019f-demo-prompt-0001");
    assert_eq!(hint.title, "帮我把登录模块重构一下，顺便补上测试");
    assert_eq!(hint.cwd, "E:\\work\\demo");
}

#[test]
fn zcode_stop_fixture_maps_to_completed_with_fallback_title() {
    // Stop payload 本身不带标题：回退为项目名（cwd 最后一段）。
    let ev = map_event("zcode", "stop", &fixture("zcode/stop.json"), None).unwrap();
    assert_eq!(ev.event, "completed");
    assert_eq!(ev.session_id.as_deref(), Some("019f-demo-prompt-0001"));
    assert_eq!(ev.title_hint.as_deref(), Some("demo"));
    assert_eq!(ev.cwd.as_deref(), Some("E:\\work\\demo"));
    assert!(ev.transcript_path.is_some());
}

#[test]
fn zcode_permission_fixture_maps_to_needs_input_with_params() {
    let ev = map_event(
        "zcode",
        "permission",
        &fixture("zcode/permission.json"),
        None,
    )
    .unwrap();
    assert_eq!(ev.event, "needs_input");
    // payload 无 message 字段时，由工具名 + tool_input 组出「要做什么＋参数」，
    // 命令做参数、助手写的 description 做理由（1.3 第 8 条），不再只报工具名。
    assert_eq!(
        ev.message.as_deref(),
        Some("工具 Bash 请求确认：cargo test（跑测试）")
    );
}

#[test]
fn zcode_tool_failure_fixture_is_transient_error() {
    let ev = map_event("zcode", "error", &fixture("zcode/tool_failure.json"), None).unwrap();
    assert_eq!(ev.event, "error");
    assert_eq!(ev.transient, Some(true));
    assert_eq!(ev.message.as_deref(), Some("文件被其他进程占用，写入失败"));
}

#[test]
fn claudecode_notification_fixture_maps_to_needs_input() {
    let ev = map_event(
        "claudecode",
        "permission",
        &fixture("claudecode/notification.json"),
        None,
    )
    .unwrap();
    assert_eq!(ev.event, "needs_input");
    assert_eq!(ev.agent, "claudecode");
    assert!(ev
        .message
        .as_deref()
        .unwrap_or_default()
        .contains("permission"));
}

/* ---- WorkBuddy：payload 结构取自本机 CLI 实现与真实 spool 事件 ---- */

#[test]
fn workbuddy_prompt_fixture_strips_injected_blocks() {
    let hint = map_prompt(&fixture("workbuddy/prompt.json")).unwrap();
    assert_eq!(hint.session_id, "dca12e73-4599-4220-845a-5f596c53b863");
    assert_eq!(hint.title, "优化这个项目，使其完全适配 WorkBuddy");
    assert_eq!(hint.cwd, "E:/project/code/agentbell");
}

#[test]
fn workbuddy_stop_fixture_maps_to_completed() {
    let ev = map_event("workbuddy", "stop", &fixture("workbuddy/stop.json"), None).unwrap();
    assert_eq!(ev.event, "completed");
    assert_eq!(ev.agent, "workbuddy");
    assert_eq!(ev.title_hint.as_deref(), Some("agentbell"));
    assert!(ev.transcript_path.is_some());
    assert!(ev
        .message
        .as_deref()
        .unwrap_or_default()
        .contains("7 项自检"));
}

#[test]
fn workbuddy_rate_limit_fixture_is_error_not_completed() {
    let ev = map_event(
        "workbuddy",
        "stop",
        &fixture("workbuddy/stop_rate_limit.json"),
        None,
    )
    .unwrap();
    assert_eq!(ev.event, "error");
    assert_eq!(ev.transient, Some(true));
    assert!(ev
        .message
        .as_deref()
        .unwrap_or_default()
        .contains("频率限制"));
}

#[test]
fn workbuddy_stop_hook_active_fixture_is_suppressed() {
    assert!(map_event(
        "workbuddy",
        "stop",
        &fixture("workbuddy/stop_hook_active.json"),
        None,
    )
    .is_none());
}

#[test]
fn workbuddy_stop_failure_fixture_is_transient_error() {
    let ev = map_event(
        "workbuddy",
        "error",
        &fixture("workbuddy/stop_failure.json"),
        None,
    )
    .unwrap();
    assert_eq!(ev.event, "error");
    assert_eq!(ev.transient, Some(true));
    assert!(ev
        .message
        .as_deref()
        .unwrap_or_default()
        .contains("upstream connect error"));
}

#[test]
fn workbuddy_tool_failure_fixture_is_transient_error() {
    let ev = map_event(
        "workbuddy",
        "error",
        &fixture("workbuddy/tool_failure.json"),
        None,
    )
    .unwrap();
    assert_eq!(ev.event, "error");
    assert_eq!(ev.transient, Some(true));
    assert_eq!(
        ev.message.as_deref(),
        Some("String to replace not found in file")
    );
}

#[test]
fn workbuddy_notification_fixture_maps_to_needs_input() {
    let ev = map_event(
        "workbuddy",
        "permission",
        &fixture("workbuddy/notification.json"),
        None,
    )
    .unwrap();
    assert_eq!(ev.event, "needs_input");
    assert!(ev
        .message
        .as_deref()
        .unwrap_or_default()
        .contains("permission"));
}

#[test]
fn workbuddy_auth_success_fixture_is_silent() {
    // 真实故障样本：消息发出、智能体刚开始工作时，WorkBuddy 先报 auth_success，
    // 旧映射把它当普通通知出卡片，表现为「一开工就误报」。
    assert!(map_event(
        "workbuddy",
        "permission",
        &fixture("workbuddy/notification_auth.json"),
        None,
    )
    .is_none());
}

#[test]
fn workbuddy_idle_prompt_fixture_is_silent() {
    // 真实故障样本：Stop 完成卡片后约 60 秒，宿主 idle 计时器触发 idle_prompt，
    // 旧映射把它当普通通知再出一张卡片，表现为「对话结束后又响一次」。
    assert!(map_event(
        "workbuddy",
        "permission",
        &fixture("workbuddy/notification_idle.json"),
        None,
    )
    .is_none());
}

#[test]
fn workbuddy_permission_fixture_composes_command() {
    let ev = map_event(
        "workbuddy",
        "permission",
        &fixture("workbuddy/permission.json"),
        None,
    )
    .unwrap();
    assert_eq!(ev.event, "needs_input");
    // WorkBuddy 的 PermissionRequest 同样带 tool_input.command：说明里组入要跑的命令。
    assert_eq!(
        ev.message.as_deref(),
        Some("工具 Bash 请求确认：cargo build --release")
    );
}

#[test]
fn workbuddy_notification_fixture_keeps_agent_wording() {
    // Notification 类待确认只有 message、没有 tool_input：沿用助手原话，不硬凑参数。
    let ev = map_event(
        "workbuddy",
        "permission",
        &fixture("workbuddy/notification.json"),
        None,
    )
    .unwrap();
    assert_eq!(ev.event, "needs_input");
    assert!(ev.message.as_deref().is_some_and(|m| !m.trim().is_empty()));
}

#[test]
fn claudecode_notification_fixture_keeps_agent_wording() {
    let ev = map_event(
        "claudecode",
        "permission",
        &fixture("claudecode/notification.json"),
        None,
    )
    .unwrap();
    assert!(ev
        .message
        .as_deref()
        .unwrap_or_default()
        .contains("permission"));
}

#[test]
fn normal_completion_mentioning_rate_limit_or_timeout_is_not_error() {
    let payload = serde_json::json!({
        "session_id": "s-normal",
        "cwd": "E:/work/demo",
        "last_assistant_message": "I refactored the overloaded method, added rate limit protection, and fixed the timed out retry test across 4 modules. All checks pass now and the documentation has been updated accordingly."
    });
    let ev = map_event("claudecode", "stop", &payload, None).unwrap();
    assert_eq!(ev.event, "completed");
}

#[test]
fn structured_error_object_and_canceled_stop_reason_map_to_error() {
    let obj_err = serde_json::json!({
        "session_id": "s-err",
        "error": {"message": "upstream 503"}
    });
    let ev = map_event("codex", "stop", &obj_err, None).unwrap();
    assert_eq!(ev.event, "error");
    assert_eq!(ev.message.as_deref(), Some("upstream 503"));

    let canceled = serde_json::json!({
        "session_id": "s-cancel",
        "stop_reason": "Canceled",
        "last_assistant_message": "Stopped"
    });
    let ev = map_event("trae", "stop", &canceled, None).unwrap();
    assert_eq!(ev.event, "error");
}

#[test]
fn duplicate_long_params_deduplicate_after_truncation() {
    let long_cmd = "x".repeat(120);
    let payload = serde_json::json!({
        "session_id": "s-dedup",
        "tool_name": "Bash",
        "tool_input": {
            "command": long_cmd,
            "path": long_cmd
        }
    });
    let ev = map_event("zcode", "permission", &payload, None).unwrap();
    let confirm = ev.tool_confirm.expect("should have tool_confirm");
    assert_eq!(confirm.params.len(), 1, "truncation before dedup");
}
