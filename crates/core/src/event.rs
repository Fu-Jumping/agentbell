use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const PROTOCOL_VERSION: u8 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub v: u8,
    pub kind: String,
    pub id: String,
    pub source: String,
    pub agent: String,
    pub event: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title_hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript_path: Option<String>,
    pub occurred_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// 临时提醒：自动收起（用于工具执行失败这类过程性告警），缺省为常驻。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transient: Option<bool>,
}

impl Event {
    pub fn new(agent: &str, event: &str, source: &str) -> Self {
        Self {
            v: PROTOCOL_VERSION,
            kind: "event".into(),
            id: Uuid::new_v4().to_string(),
            source: source.into(),
            agent: agent.into(),
            event: event.into(),
            session_id: None,
            turn_id: None,
            title_hint: None,
            cwd: None,
            message: None,
            transcript_path: None,
            occurred_at: crate::util::now_iso(),
            pid: None,
            transient: None,
        }
    }

    pub fn dedup_key(&self) -> String {
        format!(
            "{}|{}|{}|{}",
            self.agent,
            self.session_id.as_deref().unwrap_or("-"),
            self.event,
            self.turn_id.as_deref().unwrap_or("-")
        )
    }
}

pub fn level_for(event: &str) -> u8 {
    match event {
        "needs_input" => 2,
        "error" => 3,
        _ => 1,
    }
}

pub fn event_label(event: &str) -> &'static str {
    match event {
        "completed" => "已完成",
        "needs_input" => "待处理",
        "error" => "异常",
        _ => "提醒",
    }
}

pub fn event_speech(event: &str) -> &'static str {
    match event {
        "completed" => "已完成",
        "needs_input" => "需要你确认",
        "error" => "执行出错",
        _ => "发来一条提醒",
    }
}

pub fn agent_display_name(agent: &str) -> &'static str {
    match agent {
        "zcode" => "ZCode",
        "codex" => "Codex",
        "qoder" => "Qoder",
        "qoderwork" => "QoderWork",
        "qodercn" => "Qoder CN",
        "workbuddy" => "WorkBuddy",
        "dsh" => "DSH",
        "claudecode" => "Claude Code",
        "trae" => "Trae",
        "generic" => "通用",
        _ => "智能体",
    }
}
