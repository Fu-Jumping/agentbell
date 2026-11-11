//! 用 fixtures 里的 hook payload 样本验证映射。
//! 样本基于 Claude Code 家族文档化的字段结构；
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
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("读取 {} 失败：{e}", path.display()));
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
fn zcode_permission_fixture_maps_to_needs_input() {
    let ev = map_event("zcode", "permission", &fixture("zcode/permission.json"), None).unwrap();
    assert_eq!(ev.event, "needs_input");
    // payload 无 message 字段时回退到工具名。
    assert_eq!(ev.message.as_deref(), Some("工具 Bash 请求确认"));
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
