use crate::i18n::ToolConfirm;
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
    /// 待确认的工具确认结构（第 2 波跨进程拆传）：工具名 / 关键参数 / 理由
    /// 以结构化可选字段随事件带来，message 仍保留简中默认文案，桌面端按
    /// 当前语言现场重拼三语句式。旧事件与旧留底没有这份字段，反序列化取
    /// None，展示保底显示原 message。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_confirm: Option<ToolConfirm>,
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
            tool_confirm: None,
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
        // 配额用量告警（1.3 第 5 条）：普通通报级别，弹卡留底、不进待处理清单。
        "usage" => 1,
        _ => 1,
    }
}

pub fn event_label(event: &str) -> &'static str {
    match event {
        "completed" => "已完成",
        "needs_input" => "待处理",
        "error" => "异常",
        "usage" => "用量告警",
        _ => "提醒",
    }
}

pub fn event_speech(event: &str) -> &'static str {
    match event {
        "completed" => "已完成",
        "needs_input" => "需要你确认",
        "error" => "执行出错",
        "usage" => "配额快用完了",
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

/// 已登记的助手标识（与 [`agent_display_name`] 的对照一一对应，按常用顺序排列）。
/// 设置页「接入过的助手」只列这些（3.4 专属提示音 / 2.7 按助手开关）：
/// MCP 自报的杂散标识显示名统一落到兜底的「智能体」，列出来认不出是谁，不进清单。
pub fn known_agent_ids() -> &'static [&'static str] {
    &[
        "zcode",
        "codex",
        "claudecode",
        "workbuddy",
        "qoder",
        "qoderwork",
        "qodercn",
        "dsh",
        "trae",
        "generic",
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 已知名单里的每个标识都应取到非兜底的显示名，
    /// 设置页「接入过的助手」行显示的才都是认得出的名字。
    #[test]
    fn known_agent_ids_all_have_display_names() {
        for id in known_agent_ids() {
            assert_ne!(
                agent_display_name(id),
                "智能体",
                "{id} 的显示名落到了兜底值"
            );
        }
        // 没登记的标识才会落到兜底值。
        assert_eq!(agent_display_name("mybot"), "智能体");
    }

    /// 配额用量告警（1.3 第 5 条）是新提醒类型：普通级别、自己的标签与话术，
    /// 不与「普通通报」混用。
    #[test]
    fn usage_event_has_own_label_and_light_level() {
        assert_eq!(level_for("usage"), 1);
        assert_eq!(event_label("usage"), "用量告警");
        assert_eq!(event_speech("usage"), "配额快用完了");
        // 既有四类不受影响。
        assert_eq!(event_label("completed"), "已完成");
        assert_eq!(event_label("notify"), "提醒");
    }

    /// 事件标签的三语出口（第 2 波）：简中与静态 event_label 逐字一致，
    /// 繁中/英文换成对应标签；认不出的类型按「提醒」兜底。
    #[test]
    fn event_label_has_three_language_variant() {
        use crate::i18n::Lang;
        for event in ["completed", "needs_input", "error", "usage", "notify"] {
            assert_eq!(
                crate::i18n::event_label_for(event, Lang::ZhCn),
                event_label(event)
            );
        }
        assert_eq!(
            crate::i18n::event_label_for("completed", Lang::En),
            "Completed"
        );
        assert_eq!(
            crate::i18n::event_label_for("needs_input", Lang::ZhTw),
            "待處理"
        );
        assert_eq!(
            crate::i18n::event_label_for("usage", Lang::ZhTw),
            "用量警報"
        );
        assert_eq!(
            crate::i18n::event_label_for("unknown-kind", Lang::En),
            "Notice"
        );
    }

    /// 语音话术的三语出口（复核第 3 条）：简中与静态 event_speech 逐字一致，
    /// 繁中/英文换成对应念法；认不出的类型按「发来一条提醒」兜底。
    #[test]
    fn event_speech_has_three_language_variant() {
        use crate::i18n::Lang;
        for event in ["completed", "needs_input", "error", "usage", "notify"] {
            assert_eq!(
                crate::i18n::event_speech_for(event, Lang::ZhCn),
                event_speech(event)
            );
        }
        assert_eq!(
            crate::i18n::event_speech_for("completed", Lang::En),
            "has finished"
        );
        assert_eq!(
            crate::i18n::event_speech_for("needs_input", Lang::En),
            "needs your input"
        );
        assert_eq!(
            crate::i18n::event_speech_for("error", Lang::ZhTw),
            "執行出錯"
        );
        assert_eq!(
            crate::i18n::event_speech_for("usage", Lang::ZhTw),
            "額度快用完了"
        );
        assert_eq!(
            crate::i18n::event_speech_for("unknown-kind", Lang::En),
            "sent a reminder"
        );
    }

    /// 工具确认结构是可选字段：不带它的事件 JSON（旧版 CLI / 旧留底）照常
    /// 反序列化，字段缺省为 None；带它时序列化省略空结构。
    #[test]
    fn tool_confirm_field_is_optional_and_compact() {
        let ev = map_like_event_without_field();
        assert!(ev.tool_confirm.is_none(), "旧版 JSON 不带该字段应为 None");

        let mut with = Event::new("zcode", "needs_input", "hook");
        with.tool_confirm = Some(crate::i18n::ToolConfirm {
            tool: Some("Bash".into()),
            ..Default::default()
        });
        let text = serde_json::to_string(&with).unwrap();
        assert!(text.contains(r#""tool_confirm":{"tool":"Bash"}"#), "{text}");
        assert!(!text.contains("params"), "空参数列表应被省略");
    }

    /// 手写一段没有 tool_confirm 字段的事件 JSON，验证旧数据兼容。
    fn map_like_event_without_field() -> Event {
        serde_json::from_str(
            r#"{"v":1,"kind":"event","id":"x","source":"hook","agent":"zcode",
                "event":"needs_input","occurred_at":"2026-01-01T00:00:00+08:00"}"#,
        )
        .unwrap()
    }
}
