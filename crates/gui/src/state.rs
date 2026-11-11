use agentbell_core::event::{agent_display_name, event_label, event_speech, level_for};
use agentbell_core::{session, util};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};
use tauri::AppHandle;

use crate::audio::AudioJob;

#[derive(Debug, Clone, Serialize)]
pub struct Reminder {
    pub id: String,
    pub agent: String,
    pub agent_name: String,
    pub event: String,
    pub event_label: String,
    pub level: u8,
    pub title: String,
    pub project: String,
    pub session_id: String,
    pub session_short: String,
    pub cwd: String,
    pub message: String,
    pub occurred_at: String,
    pub duplicates: u32,
    /// 临时提醒：到期自动收起（用于工具执行失败这类过程性告警）。
    pub transient: bool,
}

pub struct AppState {
    pub app: OnceLock<AppHandle>,
    pub tray: OnceLock<tauri::tray::TrayIcon>,
    pub current: Mutex<Option<Reminder>>,
    pub last: Mutex<Option<Reminder>>,
    /// 尚未被用户确认的重要提醒（needs_input / 常驻 error）。
    pub pending: Mutex<Vec<Reminder>>,
    pub dedup: Mutex<HashMap<String, (Instant, String, u32)>>,
    pub audio: mpsc::Sender<AudioJob>,
    /// 定时静音的截止时刻；None 表示未静音。
    pub mute_until: Mutex<Option<Instant>>,
    self_ref: OnceLock<Weak<AppState>>,
}

impl AppState {
    pub fn new(audio: mpsc::Sender<AudioJob>) -> Arc<Self> {
        let state = Arc::new(Self {
            app: OnceLock::new(),
            tray: OnceLock::new(),
            current: Mutex::new(None),
            last: Mutex::new(None),
            pending: Mutex::new(Vec::new()),
            dedup: Mutex::new(HashMap::new()),
            audio,
            mute_until: Mutex::new(None),
            self_ref: OnceLock::new(),
        });
        let _ = state.self_ref.set(Arc::downgrade(&state));
        state
    }

    // ---------------- 静音 ----------------

    pub fn is_muted(&self) -> bool {
        let mut mute = self.mute_until.lock().unwrap();
        let muted = mute.map(|until| Instant::now() < until).unwrap_or(false);
        if !muted && mute.is_some() {
            *mute = None;
            drop(mute);
            self.update_tray_tooltip();
        }
        muted
    }

    /// 静音指定分钟；0 表示取消静音。返回剩余秒数。
    pub fn mute_for_minutes(&self, minutes: u64) -> u64 {
        let mut mute = self.mute_until.lock().unwrap();
        *mute = if minutes == 0 {
            None
        } else {
            Some(Instant::now() + Duration::from_secs(minutes * 60))
        };
        let remaining = mute
            .map(|until| until.duration_since(Instant::now()).as_secs())
            .unwrap_or(0);
        drop(mute);
        self.update_tray_tooltip();
        remaining
    }

    /// 无参调用时切换：静音中则取消，否则默认静音 30 分钟。
    pub fn toggle_mute(&self) -> bool {
        if self.is_muted() {
            self.mute_for_minutes(0);
            false
        } else {
            self.mute_for_minutes(30);
            true
        }
    }

    pub fn mute_remaining_secs(&self) -> Option<u64> {
        self.mute_until
            .lock()
            .unwrap()
            .map(|until| until.saturating_duration_since(Instant::now()).as_secs())
            .filter(|s| *s > 0)
    }

    fn update_tray_tooltip(&self) {
        if let Some(tray) = self.tray.get() {
            let text = match self.mute_remaining_secs() {
                Some(secs) => format!("AgentBell（静音中，剩余约 {} 分钟）", (secs + 59) / 60),
                None => "AgentBell".to_string(),
            };
            let _ = tray.set_tooltip(Some(text));
        }
    }

    pub fn handle_event(&self, payload: Value) -> Value {
        let agent = str_field(&payload, "agent").unwrap_or("generic").to_string();
        let mut event = str_field(&payload, "event").unwrap_or("notify").to_string();
        if !matches!(
            event.as_str(),
            "completed" | "needs_input" | "error" | "notify"
        ) {
            event = "notify".into();
        }

        let id = payload
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

        let session_id = str_field(&payload, "session_id")
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                format!(
                    "adhoc-{}-{}",
                    agent,
                    chrono::Local::now().timestamp_millis()
                )
            });

        let key = format!("{agent}|{session_id}|{event}");
        let now = Instant::now();

        let mut dedup = self.dedup.lock().unwrap();
        dedup.retain(|_, (at, _, _)| now.duration_since(*at) < Duration::from_secs(10));
        if let Some((at, reminder_id, count)) = dedup.get_mut(&key) {
            if now.duration_since(*at) < Duration::from_secs(5) {
                *count += 1;
                let reminder_id = reminder_id.clone();
                let count = *count;
                drop(dedup);
                let mut current = self.current.lock().unwrap();
                if let Some(reminder) = current.as_mut() {
                    if reminder.id == reminder_id {
                        reminder.duplicates = count;
                        crate::win::show_reminder(self, reminder);
                    }
                }
                return json!({
                    "v": 1,
                    "id": id,
                    "ok": true,
                    "accepted": true,
                    "deduped": true,
                    "reminder_id": reminder_id
                });
            }
        }
        dedup.insert(key, (now, id.clone(), 1));
        drop(dedup);

        let hint = payload
            .get("title_hint")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(|s| util::title_hint(s, 40));

        let cached = session::load_hint(&session_id);
        let cwd = str_field(&payload, "cwd")
            .map(|s| s.to_string())
            .or_else(|| cached.as_ref().map(|h| h.cwd.clone()))
            .unwrap_or_default();
        let project = if cwd.is_empty() {
            "未命名项目".to_string()
        } else {
            util::project_name(&cwd)
        };
        let title = hint
            .or_else(|| cached.as_ref().map(|h| util::title_hint(&h.title, 40)))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if cwd.is_empty() {
                    format!("未命名对话 · {}", util::session_short(&session_id))
                } else {
                    project.clone()
                }
            });

        let message = str_field(&payload, "message")
            .map(|s| util::truncate(&util::clean_text(s), 200))
            .unwrap_or_default();
        let occurred_at = str_field(&payload, "occurred_at")
            .map(|s| s.to_string())
            .unwrap_or_else(util::now_iso);

        let reminder = Reminder {
            id: id.clone(),
            agent: agent.clone(),
            agent_name: agent_display_name(&agent).to_string(),
            event: event.clone(),
            event_label: event_label(&event).to_string(),
            level: level_for(&event),
            title,
            project,
            session_short: util::session_short(&session_id),
            session_id: session_id.clone(),
            cwd,
            message,
            occurred_at,
            duplicates: 1,
            transient: str_field(&payload, "transient") == Some("true"),
        };

        let level = reminder.level;
        crate::pipe::log(&format!(
            "event agent={agent} event={event} level={level} id={}",
            reminder.id
        ));

        let suppressed_by = {
            let current = self.current.lock().unwrap();
            current
                .as_ref()
                .filter(|existing| existing.level >= 2 && existing.level > level)
                .map(|existing| existing.id.clone())
        };
        if let Some(pending_id) = suppressed_by {
            crate::pipe::log(&format!(
                "suppress level={level} id={} behind pending={pending_id}",
                reminder.id
            ));
            // 被压住的重要提醒同样计入未确认清单，只是暂不展示。
            if reminder.level >= 2 {
                self.push_pending(reminder.clone());
            }
            return json!({
                "v": 1,
                "id": id,
                "ok": true,
                "accepted": true,
                "suppressed": true,
                "pending_reminder": pending_id
            });
        }

        *self.current.lock().unwrap() = Some(reminder.clone());
        *self.last.lock().unwrap() = Some(reminder.clone());
        if level >= 2 {
            self.push_pending(reminder.clone());
        }

        crate::win::show_reminder(self, &reminder);

        if !self.is_muted() {
            let _ = self.audio.send(AudioJob::Beep(level));
            let speech = format!(
                "{} {}，对话《{}》",
                reminder.agent_name,
                event_speech(&event),
                util::truncate(&reminder.title, 20)
            );
            let _ = self.audio.send(AudioJob::Speak(speech));
        }

        // 普通提醒与临时提醒（工具执行失败）到期自动收起：只撤销这一条，不动其他待处理。
        if level == 1 || reminder.transient {
            if let Some(this) = self.self_ref.get().and_then(|w| w.upgrade()) {
                let reminder_id = reminder.id.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(8)).await;
                    this.dismiss(&reminder_id, "auto-hide:transient");
                });
            }
        }

        json!({
            "v": 1,
            "id": id,
            "ok": true,
            "accepted": true,
            "deduped": false,
            "reminder_id": reminder.id,
            "level": level
        })
    }

    fn push_pending(&self, mut reminder: Reminder) {
        let mut pending = self.pending.lock().unwrap();
        // 同一会话同一事件的旧条目先移除，保留最新一条并累计次数。
        let (agent, session, event) = (
            reminder.agent.clone(),
            reminder.session_id.clone(),
            reminder.event.clone(),
        );
        let same = |r: &Reminder| r.agent == agent && r.session_id == session && r.event == event;
        if let Some(existing) = pending.iter().find(|r| same(r)) {
            if existing.duplicates > 1 {
                reminder.duplicates += existing.duplicates - 1;
            }
        }
        pending.retain(|r| !same(r));
        pending.push(reminder);
        let overflow = pending.len().saturating_sub(50);
        if overflow > 0 {
            pending.drain(..overflow);
        }
    }

    pub fn ack_all(&self, reason: &str) {
        let current_id = self
            .current
            .lock()
            .unwrap()
            .as_ref()
            .map(|r| r.id.clone())
            .unwrap_or_else(|| "-".into());
        let cleared = self.pending.lock().unwrap().len();
        crate::pipe::log(&format!(
            "ack_all reason={reason} reminder={current_id} cleared_pending={cleared}"
        ));
        crate::win::hide_card(self);
        *self.current.lock().unwrap() = None;
        self.pending.lock().unwrap().clear();
    }

    /// 撤销单条提醒（自动收起 / 列表行内 ×）：只处理这一条，其他待处理保持不变。
    pub fn dismiss(&self, id: &str, reason: &str) {
        let mut pending = self.pending.lock().unwrap();
        let before = pending.len();
        pending.retain(|r| r.id != id);
        let removed = before != pending.len();
        drop(pending);
        if removed {
            crate::pipe::log(&format!("dismiss reason={reason} id={id}"));
        }
        let is_current = self
            .current
            .lock()
            .unwrap()
            .as_ref()
            .map(|r| r.id == id)
            .unwrap_or(false);
        if is_current {
            crate::win::hide_card(self);
            *self.current.lock().unwrap() = None;
            // 列表可能还开着：刷新为剩余项。
            crate::win::show_pending_list(self);
        }
    }

    /// 打开待处理列表视图（无待处理时不动作）。
    pub fn open_pending_list(&self) {
        crate::win::show_pending_list(self);
    }

    pub fn pending(&self) -> usize {
        self.pending.lock().unwrap().len()
    }

    /// 未确认提醒的摘要（status / MCP list_pending 用）。
    pub fn pending_summaries(&self) -> Value {
        let pending = self.pending.lock().unwrap();
        Value::Array(
            pending
                .iter()
                .map(|r| {
                    json!({
                        "id": r.id,
                        "agent": r.agent,
                        "agent_name": r.agent_name,
                        "event": r.event,
                        "event_label": r.event_label,
                        "level": r.level,
                        "title": r.title,
                        "project": r.project,
                        "occurred_at": r.occurred_at,
                        "duplicates": r.duplicates,
                    })
                })
                .collect(),
        )
    }

    pub fn show_last(&self) {
        if let Some(reminder) = self.last.lock().unwrap().clone() {
            *self.current.lock().unwrap() = Some(reminder.clone());
            crate::win::show_reminder(self, &reminder);
        }
    }

    /// 待处理列表视图需要的完整数据。
    pub fn pending_items(&self) -> Vec<Reminder> {
        self.pending.lock().unwrap().clone()
    }

    pub fn current_summary(&self) -> Value {
        self.current
            .lock()
            .unwrap()
            .as_ref()
            .map(|r| {
                json!({
                    "id": r.id,
                    "agent": r.agent,
                    "event": r.event,
                    "title": r.title,
                    "project": r.project,
                    "level": r.level,
                    "duplicates": r.duplicates,
                })
            })
            .unwrap_or(Value::Null)
    }

    pub fn emit_test(&self) {
        let reminder = Reminder {
            id: uuid::Uuid::new_v4().to_string(),
            agent: "agentbell".into(),
            agent_name: "AgentBell".into(),
            event: "notify".into(),
            event_label: "提醒".into(),
            level: 1,
            title: "测试提醒：链路正常".into(),
            project: "本机".into(),
            session_id: "test".into(),
            session_short: "test".into(),
            cwd: String::new(),
            message: "如果你看到了这张卡片并听到了语音，说明提醒链路正常。".into(),
            occurred_at: util::now_iso(),
            duplicates: 1,
            transient: false,
        };
        *self.current.lock().unwrap() = Some(reminder.clone());
        *self.last.lock().unwrap() = Some(reminder.clone());
        crate::win::show_reminder(self, &reminder);
        if !self.is_muted() {
            let _ = self.audio.send(AudioJob::Beep(1));
            let _ = self
                .audio
                .send(AudioJob::Speak("AgentBell 测试提醒，链路正常".into()));
        }
    }
}

pub fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(|v| v.as_str())
}
