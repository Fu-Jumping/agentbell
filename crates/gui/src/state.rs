use agentbell_core::event::{agent_display_name, event_label, event_speech, level_for};
use agentbell_core::{session, util};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};
use tauri::AppHandle;

use crate::audio::AudioJob;
use crate::settings::{Settings, VoiceScope};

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
    /// 点开后的落点档位：session / workspace / directory；空串表示无可打开目标。
    pub handoff: String,
    pub message: String,
    pub occurred_at: String,
    pub duplicates: u32,
    /// 临时提醒：到期自动收起（用于工具执行失败这类过程性告警）。
    pub transient: bool,
}

/// 同一会话中，同一份最终回复视为同一次工作结束；该窗口内只提醒一次。
/// 取 10 分钟：足以覆盖宿主 idle 通知、重复 hook、spool 延迟补发，
/// 又不会把用户的下一轮任务（通常有新的最终回复）误判成重复。
const COMPLETION_DEDUP_TTL: Duration = Duration::from_secs(10 * 60);
/// 太短的回复（如「好的」「已完成」）不足以区分两次独立工作，不参与内容指纹去重。
const COMPLETION_FINGERPRINT_MIN_CHARS: usize = 24;
/// 实时提醒在路上耽搁超过这个时长就不再读出（只弹卡片）：
/// 正常送达都在数秒内，迟到几分钟的多半是积压补投，读出来已是旧闻。
pub const LIVE_VOICE_MAX_AGE_SECS: i64 = 5 * 60;

/// 连响报警阈值：同一提醒 5 秒内重复累计到这次数时，额外放一声急促的双响。
const RAPID_REPEAT_ALERT_THRESHOLD: u32 = 5;
/// 无人回应重呼：每轮开始 30 秒后重放一次原提示音。
const REALERT_FIRST_DELAY: Duration = Duration::from_secs(30);
/// 无人回应重呼：每轮长 2 分钟，第 2 分钟整换成最重的错误档警告音（即本轮结束前）。
const REALERT_ROUND_SECS: Duration = Duration::from_secs(2 * 60);
/// 无人回应重呼：满 3 轮（约 6 分钟）后停止，卡片继续挂着。
const REALERT_MAX_ROUNDS: u32 = 3;
/// 会话动态序号的保留时长：超过没再动的会话条目清掉，避免表越长越大。
const SESSION_SEQ_TTL: Duration = Duration::from_secs(60 * 60);

/// 解析事件的发生时间，返回距今的秒数；解析不了按刚发生处理（返回 0）。
pub fn occurred_age_secs(occurred_at: &str) -> i64 {
    match chrono::DateTime::parse_from_rfc3339(occurred_at) {
        Ok(at) => chrono::Local::now()
            .signed_duration_since(at.with_timezone(&chrono::Local))
            .num_seconds(),
        Err(_) => 0,
    }
}

/// 由标题线索 + 最终回复正文生成指纹。重复 hook 的正文逐字相同；
/// 新一轮工作给出不同最终回复，指纹随之变化。
fn completion_fingerprint(message: &str, title_hint: Option<&str>) -> Option<String> {
    let msg = message.trim();
    if msg.chars().count() < COMPLETION_FINGERPRINT_MIN_CHARS {
        return None;
    }
    let mut out = String::with_capacity(msg.len() + 16);
    out.push_str(title_hint.unwrap_or(""));
    out.push('\u{1f}');
    out.push_str(msg);
    Some(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventOrigin {
    Live,
    StartupReplay,
}

pub struct AppState {
    pub app: OnceLock<AppHandle>,
    pub tray: OnceLock<tauri::tray::TrayIcon>,
    pub current: Mutex<Option<Reminder>>,
    pub last: Mutex<Option<Reminder>>,
    /// 尚未被用户确认的重要提醒（needs_input / 常驻 error）。
    pub pending: Mutex<Vec<Reminder>>,
    pub dedup: Mutex<HashMap<String, (Instant, String, u32)>>,
    /// 工作结束（completed）的内容指纹：`{agent}|{session}` → (指纹, 时间)。
    /// `dedup` 只覆盖 5 秒内的连发；本表覆盖更晚到达的同一份最终结果，
    /// 防止重复注册的 Stop/FinalStop、MCP 二次 notify 等造成第二次提醒。
    /// 同一会话的不同最终回复指纹不同，不会被误合并。
    pub completion_fingerprints: Mutex<HashMap<String, (String, Instant)>>,
    pub audio: mpsc::Sender<AudioJob>,
    /// 定时静音的截止时刻；None 表示未静音。
    pub mute_until: Mutex<Option<Instant>>,
    /// 用户设置（弹窗位置、提示音/语音开关、音量、错误提醒开关），改动即落盘。
    pub settings: Mutex<Settings>,
    /// 卡片最近一次锚定用的逻辑尺寸（宽, 高）：设置里换位置时按它重新摆放。
    pub card_size: Mutex<(f64, f64)>,
    /// 会话动态序号：`agent|session` → (序号, 最近一次动态时间)。
    /// 无人回应重呼用它判断「该会话有新动态」：序号一变就停。
    pub session_seq: Mutex<HashMap<String, (u64, Instant)>>,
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
            completion_fingerprints: Mutex::new(HashMap::new()),
            audio,
            mute_until: Mutex::new(None),
            settings: Mutex::new(crate::settings::load()),
            card_size: Mutex::new((380.0, 178.0)),
            session_seq: Mutex::new(HashMap::new()),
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

    /// 免打扰时段是否生效中：设置开启且当前时间落在时段内。
    /// 时段内不出声、不念话，卡片照常弹出并照常计数（静音优先级仍在其上）。
    fn in_dnd_window(&self) -> bool {
        let s = self.settings.lock().unwrap();
        s.dnd_enabled && minute_in_window(local_minute_now(), s.dnd_start_min, s.dnd_end_min)
    }

    /// 夜间轻声（安静时段）是否生效中：设置开启且当前时间落在时段内。
    fn in_quiet_window(&self) -> bool {
        let s = self.settings.lock().unwrap();
        s.quiet_enabled && minute_in_window(local_minute_now(), s.quiet_start_min, s.quiet_end_min)
    }

    /// 按当前设置发出提示音与语音播报。优先级从高到低：
    /// 静音 / 免打扰时段（完全无声不念话）→ 夜间轻声（换最轻星号音、语音音量减半）。
    /// 提示音按提醒级别取当档配置（三档分事件音），某档没配退回全局提示音，再退回系统默认音。
    fn play_alert(&self, level: u8, speech: String) {
        if self.is_muted() || self.in_dnd_window() {
            return;
        }
        let quiet = self.in_quiet_window();
        let (sound, voice, scope) = {
            let s = self.settings.lock().unwrap();
            (s.sound, s.voice, s.voice_scope)
        };
        if sound {
            let _ = self.audio.send(self.alert_sound_job(level, quiet));
        }
        if voice && (scope == VoiceScope::All || level >= 2) {
            let (volume, voice_id, rate) = {
                let s = self.settings.lock().unwrap();
                // 夜间轻声：语音音量压到设置值的一半。
                let volume = if quiet {
                    s.voice_volume / 2
                } else {
                    s.voice_volume
                };
                (volume, s.voice_id.clone(), s.voice_rate)
            };
            let _ = self.audio.send(AudioJob::Speak {
                text: speech,
                volume,
                voice: voice_id,
                rate,
            });
        }
    }

    /// 组装一条提示音任务。夜间轻声时段一律换成最轻的星号音（系统默认音的轻档）；
    /// 否则按级别取当档自定义音频，没配的档退回全局音频，再退回系统默认音。
    fn alert_sound_job(&self, level: u8, quiet: bool) -> AudioJob {
        if quiet {
            return AudioJob::Sound { level: 1, file: None };
        }
        let file = {
            let s = self.settings.lock().unwrap();
            let tier = match level {
                2 => s.sound_file_needs_input.clone(),
                3 => s.sound_file_error.clone(),
                _ => s.sound_file_completed.clone(),
            };
            custom_path(tier.or_else(|| s.sound_file.clone()))
        };
        AudioJob::Sound { level, file }
    }

    /// 连响报警：同一提醒短时间重复太多时额外放一声急促的双响。
    /// 与普通提醒同样受静音、免打扰时段约束；夜间轻声时段降到最轻一档。
    fn play_repeat_alarm(&self, level: u8) {
        if self.is_muted() || self.in_dnd_window() {
            return;
        }
        let sound_on = self.settings.lock().unwrap().sound;
        if !sound_on {
            return;
        }
        let level = if self.in_quiet_window() { 1 } else { level };
        let _ = self.audio.send(AudioJob::Alarm { level });
    }

    /// 无人回应重呼的提示音：`heavy=false` 重放原提示音（与首次提醒同一取音规则），
    /// `heavy=true` 换成最重的错误档系统警告音。夜间轻声时段一并降到最轻档；
    /// 静音与免打扰时段内不出声（重呼只有声、不念话）。
    fn play_realert_sound(&self, level: u8, heavy: bool) {
        if self.is_muted() || self.in_dnd_window() {
            return;
        }
        let quiet = self.in_quiet_window();
        if heavy {
            let _ = self.audio.send(AudioJob::Sound {
                level: if quiet { 1 } else { 3 },
                file: None,
            });
        } else {
            let _ = self.audio.send(self.alert_sound_job(level, quiet));
        }
    }

    /// 无人回应重呼是否该停，只认两个信号：
    /// 1）该会话有新动态（动态序号变了）；
    /// 2）用户已经处理了这条提醒——点了卡片上的「知道了」或列表单条确认之后，
    ///    当前卡片与待处理清单里都不再有它。
    /// 绝不监听全局键盘。
    fn realert_finished(&self, reminder_id: &str, session_key: &str, seq_at_spawn: u64) -> bool {
        if self
            .session_seq
            .lock()
            .unwrap()
            .get(session_key)
            .map(|(seq, _)| *seq)
            .unwrap_or(0)
            != seq_at_spawn
        {
            return true;
        }
        let in_current = self
            .current
            .lock()
            .unwrap()
            .as_ref()
            .map(|r| r.id == reminder_id)
            .unwrap_or(false);
        let in_pending = self
            .pending
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.id == reminder_id);
        !(in_current || in_pending)
    }

    /// 给一条已弹出的重要提醒挂上无人回应重呼：
    /// 每轮 2 分钟——30 秒无人理重放原提示音，2 分钟整换最重的错误档警告音；
    /// 满 3 轮（约 6 分钟）停止，卡片继续挂着。
    fn spawn_realert(&self, reminder: &Reminder) {
        let Some(state) = self.self_ref.get().and_then(|w| w.upgrade()) else {
            return;
        };
        let key = format!("{}|{}", reminder.agent, reminder.session_id);
        // 捕捉发起时的会话动态序号：此后该会话一旦出现新事件（新动态）就停。
        let seq = self
            .session_seq
            .lock()
            .unwrap()
            .get(&key)
            .map(|(seq, _)| *seq)
            .unwrap_or(0);
        let id = reminder.id.clone();
        let level = reminder.level;
        tauri::async_runtime::spawn(async move {
            for _round in 1..=REALERT_MAX_ROUNDS {
                tokio::time::sleep(REALERT_FIRST_DELAY).await;
                if state.realert_finished(&id, &key, seq) {
                    return;
                }
                state.play_realert_sound(level, false);
                tokio::time::sleep(REALERT_ROUND_SECS - REALERT_FIRST_DELAY).await;
                if state.realert_finished(&id, &key, seq) {
                    return;
                }
                state.play_realert_sound(level, true);
            }
        });
    }

    /// 设置页「试听」：只放提示音、不念语音，也不看提示音开关——点了就是要听。
    /// `path` 用于试听刚选好、还没落盘的文件；不传就按当前设置放。
    pub fn preview_sound(&self, path: Option<String>) {
        let chosen = match path {
            Some(path) => Some(path),
            None => self.settings.lock().unwrap().sound_file.clone(),
        };
        let _ = self.audio.send(AudioJob::Sound {
            level: 1,
            file: custom_path(chosen),
        });
    }

    /// 组装语音文案：助手名 + 事件话术 + 对话标题。
    /// 待确认与出错在「语音念详细内容」开着时，末尾追加详情的前 30 字——
    /// 人不在屏幕前时语音是唯一信息通道，只念「需要你确认」决定不了要不要起身。
    fn build_speech(&self, reminder: &Reminder) -> String {
        let mut speech = format!(
            "{} {}，对话《{}》",
            reminder.agent_name,
            event_speech(&reminder.event),
            util::truncate(&reminder.title, 20)
        );
        if reminder.event == "needs_input" || reminder.event == "error" {
            let details = self.settings.lock().unwrap().voice_details;
            if details && !reminder.message.is_empty() {
                let prefix = if reminder.event == "needs_input" {
                    "要确认的是"
                } else {
                    "原因是"
                };
                speech.push_str(&format!(
                    "，{prefix}{}",
                    speech_excerpt(&reminder.message, 30)
                ));
            }
        }
        speech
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

    pub fn handle_event(&self, payload: Value, origin: EventOrigin) -> Value {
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

        // 错误型提醒默认静默：写代码时命令失败、工具重试属于常态，逐条弹卡只是噪音。
        // 卡片、提示音、语音、待处理计数一律不动，只在设置里打开「运行出错时弹卡片」后才照常提醒。
        if event == "error" && !self.settings.lock().unwrap().notify_errors {
            crate::pipe::log(&format!("suppress error agent={agent} id={id} reason=errors_off"));
            return json!({
                "v": 1,
                "id": id,
                "ok": true,
                "accepted": false,
                "suppressed": true,
                "reason": "error_alerts_disabled"
            });
        }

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
                // 连响报警：同一提醒 5 秒内重复累计到阈值时，额外放一声急促的双响，
                // 给「助手陷在循环里反复触发」一个听得出来的信号。卡片上的 ×N
                // 计数照常更新并已加大加醒目（界面样式见 index.html）。
                if count == RAPID_REPEAT_ALERT_THRESHOLD {
                    self.play_repeat_alarm(level_for(&event));
                }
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
        // 内容指纹兜底：上面的 5 秒窗口只挡连发；宿主 idle 通知、重复 hook、
        // MCP 二次 notify 等可能更晚到达，但携带的是同一份最终回复。
        if event == "completed" {
            let fp = completion_fingerprint(
                str_field(&payload, "message").unwrap_or(""),
                str_field(&payload, "title_hint"),
            );
            if let Some(fp) = fp {
                let fp_key = format!("{agent}|{session_id}");
                let mut ledger = self.completion_fingerprints.lock().unwrap();
                ledger.retain(|_, (_, at)| now.duration_since(*at) < COMPLETION_DEDUP_TTL);
                if ledger.get(&fp_key).map(|(prev, _)| prev == &fp).unwrap_or(false) {
                    crate::pipe::log(&format!(
                        "dedup completion by fingerprint agent={agent} session={session_id} id={id}"
                    ));
                    return json!({
                        "v": 1,
                        "id": id,
                        "ok": true,
                        "accepted": true,
                        "deduped": true,
                        "reason": "duplicate_completion"
                    });
                }
                ledger.insert(fp_key, (fp, now));
            }
        }

        dedup.insert(key, (now, id.clone(), 1));
        drop(dedup);

        // 会话动态序号 +1：任何被接受的新事件都算该会话的新动态，
        // 停掉这个会话上仍在等待的「无人回应重呼」。5 秒内的重复连发
        // 与重复的同一份完成回复不算（那是提醒自己又来了一遍，不是新动态）。
        let session_key = format!("{agent}|{session_id}");
        {
            let mut seq = self.session_seq.lock().unwrap();
            seq.retain(|_, (_, at)| now.duration_since(*at) < SESSION_SEQ_TTL);
            let entry = seq.entry(session_key.clone()).or_insert((0, now));
            entry.0 += 1;
            entry.1 = now;
        }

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
            cwd: cwd.clone(),
            handoff: agentbell_core::handoff::resolve(&agent, &session_id, &cwd)
                .map(|target| target.tier().to_string())
                .unwrap_or_default(),
            message,
            occurred_at,
            duplicates: 1,
            transient: str_field(&payload, "transient") == Some("true"),
        };

        let level = reminder.level;
        crate::pipe::log(&format!(
            "event agent={agent} event={event} level={level} id={} handoff={}",
            reminder.id,
            if reminder.handoff.is_empty() {
                "none"
            } else {
                reminder.handoff.as_str()
            }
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

        // 免打扰时段可选「连卡片也不弹」：只跳过展示，入账照旧，托盘列表仍能找回。
        let hide_card = self.in_dnd_window() && self.settings.lock().unwrap().dnd_hide_cards;
        if !hide_card {
            crate::win::show_reminder(self, &reminder);
        }

        // 无人回应重呼：重要提醒（待确认/常驻出错）弹卡后若没人理，按轮次重放提示音。
        // 只对实时事件生效：启动补发的是旧闻，翻待处理清单即可，不必出声催。
        if origin == EventOrigin::Live
            && level >= 2
            && self.settings.lock().unwrap().realert
            && !hide_card
        {
            self.spawn_realert(&reminder);
        }

        if origin == EventOrigin::Live {
            let age_secs = occurred_age_secs(&reminder.occurred_at);
            if age_secs > LIVE_VOICE_MAX_AGE_SECS {
                // 迟到的实时提醒只弹卡不读出：正常送达在数秒内，迟到几分钟的
                // 多半是宿主积压后的补投，此时读出来已是旧闻。
                crate::pipe::log(&format!(
                    "suppress stale voice id={} age_secs={age_secs}",
                    reminder.id
                ));
            } else {
                let speech = self.build_speech(&reminder);
                self.play_alert(level, speech);
            }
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
            handoff: String::new(),
            message: "如果你看到了这张卡片并听到了语音，说明提醒链路正常。".into(),
            occurred_at: util::now_iso(),
            duplicates: 1,
            transient: false,
        };
        *self.current.lock().unwrap() = Some(reminder.clone());
        *self.last.lock().unwrap() = Some(reminder.clone());
        crate::win::show_reminder(self, &reminder);
        self.play_alert(1, "AgentBell 测试提醒，链路正常".into());
    }
}

pub fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(|v| v.as_str())
}

/// 设置里存的是字符串路径；文件被删掉时返回 None，播放端据此回落系统默认音。
fn custom_path(path: Option<String>) -> Option<PathBuf> {
    path.map(PathBuf::from).filter(|p| p.is_file())
}

/// 当前本机时间的分钟数（0–1439）。
fn local_minute_now() -> u32 {
    use chrono::Timelike;
    let t = chrono::Local::now().time();
    t.hour() * 60 + t.minute()
}

/// 分钟是否落在 [start, end) 窗口内；start > end 表示跨零点（如 22:00–07:00）。
/// 起止相同视为空窗口（不生效），免得误伤一整天。
fn minute_in_window(now_min: u32, start_min: u32, end_min: u32) -> bool {
    if start_min == end_min {
        return false;
    }
    if start_min < end_min {
        now_min >= start_min && now_min < end_min
    } else {
        now_min >= start_min || now_min < end_min
    }
}

/// 语音念详情用的截断：直接取前 `max_chars` 个字，不加省略号（朗读时不念符号）。
fn speech_excerpt(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn state() -> (Arc<AppState>, mpsc::Receiver<AudioJob>) {
        let (tx, rx) = mpsc::channel();
        let state = AppState::new(tx);
        *state.settings.lock().unwrap() = Settings::default();
        *state.mute_until.lock().unwrap() = None;
        (state, rx)
    }

    /// 当前本机时间的分钟数（测试里构造「一定包含现在」的时段窗口用）。
    fn minute_now() -> u32 {
        local_minute_now()
    }

    /// 造一个一定包含当前时刻、且往后还宽限一分钟的时段窗口：
    /// [now-1, now+1)，正常与跨零点两种形态都成立，分钟翻页也不会误判。
    fn window_covering_now() -> (u32, u32) {
        let m = minute_now();
        ((m + 1439) % 1440, (m + 2) % 1440)
    }

    /// 把 5 秒连发窗口的条目老化到 8 秒前，模拟「结束后一段时间才到达」。
    fn age_quick_dedup(state: &AppState, agent: &str, session: &str) {
        let mut dedup = state.dedup.lock().unwrap();
        let key = format!("{agent}|{session}|completed");
        if let Some((at, _, _)) = dedup.get_mut(&key) {
            *at = Instant::now() - Duration::from_secs(8);
        }
    }

    #[test]
    fn live_event_still_enqueues_sound_and_speech() {
        let (st, audio_rx) = state();
        let response = st.handle_event(
            json!({
                "kind": "event",
                "id": "live-needs-input",
                "agent": "workbuddy",
                "event": "needs_input",
                "session_id": "live-session",
                "title_hint": "实时待处理验收"
            }),
            EventOrigin::Live,
        );

        assert_eq!(response["deduped"], json!(false));
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound {
                level: 2,
                file: None
            }
        ));
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Speak { text, volume: 80, .. }
                if text == "WorkBuddy 需要你确认，对话《实时待处理验收》"
        ));
        assert!(matches!(
            audio_rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
    }

    #[test]
    fn late_live_event_shows_card_without_voice() {
        let (st, audio_rx) = state();
        let late = (chrono::Local::now() - chrono::Duration::minutes(10))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
        let response = st.handle_event(
            json!({
                "kind": "event",
                "id": "live-late",
                "agent": "workbuddy",
                "event": "needs_input",
                "session_id": "late-session",
                "title_hint": "迟到十分钟才送到的提醒",
                "occurred_at": late
            }),
            EventOrigin::Live,
        );

        // 卡片照常展示（状态已更新），但不产生任何声音任务。
        assert_eq!(response["accepted"], json!(true));
        assert_eq!(st.current_summary()["id"], json!("live-late"));
        assert!(matches!(
            audio_rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
    }

    #[test]
    fn explicit_test_reminder_still_enqueues_sound_and_speech() {
        let (st, audio_rx) = state();

        st.emit_test();

        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound {
                level: 1,
                file: None
            }
        ));
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Speak { text, volume: 80, .. }
                if text == "AgentBell 测试提醒，链路正常"
        ));
        assert!(matches!(
            audio_rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
    }

    #[test]
    fn completion_fingerprint_needs_substantive_text() {
        assert!(completion_fingerprint("好的", Some("t")).is_none());
        let first = "已完成 WorkBuddy 适配改造，7 项自检全部通过，重复提醒已修复。";
        let second = "另一份最终回复：报告已经整体重写，内容与上一轮完全不同。";
        assert!(completion_fingerprint(first, Some("t")).is_some());
        assert_ne!(
            completion_fingerprint(first, Some("t")),
            completion_fingerprint(second, Some("t"))
        );
    }

    #[test]
    fn late_duplicate_completion_is_suppressed() {
        let (st, _audio_rx) = state();
        let first = json!({
            "kind": "event", "agent": "workbuddy", "event": "completed",
            "session_id": "s-dup", "title_hint": "适配修复",
            "message": "已完成 WorkBuddy 适配改造，7 项自检全部通过，重复提醒已修复。"
        });
        assert_eq!(
            st.handle_event(first.clone(), EventOrigin::Live)["deduped"],
            json!(false)
        );

        age_quick_dedup(&st, "workbuddy", "s-dup");
        let mut second = first.clone();
        second["id"] = json!("late-duplicate-id");
        let response = st.handle_event(second, EventOrigin::Live);
        assert_eq!(response["deduped"], json!(true));
        assert_eq!(response["reason"], json!("duplicate_completion"));
    }

    #[test]
    fn distinct_completion_in_same_session_still_alerts() {
        let (st, _audio_rx) = state();
        let first = json!({
            "kind": "event", "agent": "workbuddy", "event": "completed",
            "session_id": "s-next", "title_hint": "适配修复",
            "message": "第一轮：已完成 WorkBuddy 适配改造，7 项自检全部通过。"
        });
        assert_eq!(
            st.handle_event(first, EventOrigin::Live)["deduped"],
            json!(false)
        );

        age_quick_dedup(&st, "workbuddy", "s-next");
        let next = json!({
            "kind": "event", "agent": "workbuddy", "event": "completed",
            "session_id": "s-next", "title_hint": "适配修复",
            "message": "第二轮：新增内容指纹去重并完成全量回归测试，结果全部通过。"
        });
        assert_eq!(
            st.handle_event(next, EventOrigin::Live)["deduped"],
            json!(false)
        );
    }

    // ---------------- 语音念详情（3.3） ----------------

    #[test]
    fn needs_input_speech_appends_details() {
        let (st, audio_rx) = state();
        let message = "我想把 crates/core/src/event.rs 里的 level_for 改成枚举，再统一调整映射逻辑";
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-detail", "title_hint": "详情验收",
                "message": message
            }),
            EventOrigin::Live,
        );
        let _ = audio_rx.try_recv().unwrap(); // 提示音
        let AudioJob::Speak { text, .. } = audio_rx.try_recv().unwrap() else {
            panic!("第二条应是语音任务");
        };
        assert!(text.starts_with("WorkBuddy 需要你确认，对话《详情验收》"), "{text}");
        assert!(text.contains("，要确认的是"), "{text}");
        // 详情只取前 30 个字。
        assert!(text.ends_with(&speech_excerpt(message, 30)), "{text}");
        assert!(!text.ends_with(&speech_excerpt(message, 31)), "{text}");
    }

    #[test]
    fn error_speech_appends_reason() {
        let (st, audio_rx) = state();
        *st.settings.lock().unwrap() = Settings {
            notify_errors: true,
            ..Settings::default()
        };
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "error",
                "session_id": "s-err", "title_hint": "出错验收",
                "message": "命令退出码 1：找不到指定的文件或目录"
            }),
            EventOrigin::Live,
        );
        let _ = audio_rx.try_recv().unwrap();
        let AudioJob::Speak { text, .. } = audio_rx.try_recv().unwrap() else {
            panic!("第二条应是语音任务");
        };
        assert!(text.contains("，原因是"), "{text}");
    }

    #[test]
    fn completed_speech_stays_short() {
        let (st, audio_rx) = state();
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "s-short", "title_hint": "简短验收",
                "message": "已完成全部改造，重复提醒已修复。"
            }),
            EventOrigin::Live,
        );
        let _ = audio_rx.try_recv().unwrap(); // 提示音
        let AudioJob::Speak { text, .. } = audio_rx.try_recv().unwrap() else {
            panic!("第二条应是语音任务");
        };
        assert!(
            !text.contains("要确认的是") && !text.contains("原因是"),
            "已完成保持简短：{text}"
        );
    }

    // ---------------- 语音播报范围（2.5） ----------------

    #[test]
    fn voice_scope_important_only_skips_low_level_speech() {
        let (st, audio_rx) = state();
        *st.settings.lock().unwrap() = Settings {
            voice_scope: VoiceScope::ImportantOnly,
            ..Settings::default()
        };
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "s-scope", "title_hint": "范围验收"
            }),
            EventOrigin::Live,
        );
        // 提示音照放，语音跳过。
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound { level: 1, .. }
        ));
        assert!(matches!(
            audio_rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));

        // 待确认照念。
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-scope2", "title_hint": "范围验收二"
            }),
            EventOrigin::Live,
        );
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound { level: 2, .. }
        ));
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Speak { .. }
        ));
    }

    // ---------------- 分事件配声音（3.2） ----------------

    fn temp_wav(tag: &str, content: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("agentbell-tier-{tag}-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("ding.wav");
        std::fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn per_event_sound_prefers_tier_then_falls_back_to_global() {
        let (st, audio_rx) = state();
        let tier = temp_wav("tier", b"RIFF\x24\x00\x00\x00WAVEfmt ");
        let global = temp_wav("global", b"RIFF\x26\x00\x00\x00WAVEfmt ");
        let mut settings = Settings::default();
        settings.sound_file = Some(global.to_string_lossy().into_owned());
        settings.sound_file_error = Some(tier.to_string_lossy().into_owned());
        settings.notify_errors = true;
        *st.settings.lock().unwrap() = settings;

        // 出错档有自己的配置：用出错档。
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "error",
                "session_id": "s-tier", "title_hint": "取音验收"
            }),
            EventOrigin::Live,
        );
        let AudioJob::Sound { file, .. } = audio_rx.try_recv().unwrap() else {
            panic!("出错档应有提示音任务");
        };
        assert_eq!(file.as_deref(), Some(tier.as_path()), "出错档用自己的音");
        let _ = audio_rx.try_recv().unwrap(); // 随后的语音任务，与本条无关

        // 先把挂着的出错卡确认掉，免得下一条待确认被压在它后面不出声。
        st.ack_all("test:clear-tier");

        // 待确认档没配：退回全局音（旧设置里的单个提示音就是全局音）。
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-tier2", "title_hint": "取音验收二"
            }),
            EventOrigin::Live,
        );
        let AudioJob::Sound { file, .. } = audio_rx.try_recv().unwrap() else {
            panic!("待确认档应有提示音任务");
        };
        assert_eq!(file.as_deref(), Some(global.as_path()), "没配的档退回全局音");

        // 清理临时文件。
        let _ = std::fs::remove_dir_all(tier.parent().unwrap());
        let _ = std::fs::remove_dir_all(global.parent().unwrap());
    }

    // ---------------- 嗓音与语速（3.9） ----------------

    #[test]
    fn speech_job_carries_voice_and_rate() {
        let (st, audio_rx) = state();
        *st.settings.lock().unwrap() = Settings {
            voice_id: Some("zh-huihui".into()),
            voice_rate: 3,
            ..Settings::default()
        };
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-voice", "title_hint": "嗓音验收"
            }),
            EventOrigin::Live,
        );
        let _ = audio_rx.try_recv().unwrap();
        let AudioJob::Speak { voice, rate, .. } = audio_rx.try_recv().unwrap() else {
            panic!("应有语音任务");
        };
        assert_eq!(voice.as_deref(), Some("zh-huihui"));
        assert_eq!(rate, 3);

        // 没选嗓音时任务不带人声，播放端保持系统默认。
        let (st, audio_rx) = state();
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "s-voice2", "title_hint": "嗓音验收二"
            }),
            EventOrigin::Live,
        );
        let _ = audio_rx.try_recv().unwrap();
        let AudioJob::Speak { voice, rate, .. } = audio_rx.try_recv().unwrap() else {
            panic!("应有语音任务");
        };
        assert!(voice.is_none());
        assert_eq!(rate, -1);
    }

    // ---------------- 夜间轻声（3.6） ----------------

    #[test]
    fn quiet_hours_lighten_sound_and_halve_voice() {
        let (st, audio_rx) = state();
        let (start, end) = window_covering_now();
        *st.settings.lock().unwrap() = Settings {
            quiet_enabled: true,
            quiet_start_min: start,
            quiet_end_min: end,
            ..Settings::default()
        };
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-quiet", "title_hint": "轻声验收",
                "message": "需要确认一些内容"
            }),
            EventOrigin::Live,
        );
        // 提示音一律换成最轻的星号音（系统默认音的轻档），不用自定义音。
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound {
                level: 1,
                file: None
            }
        ));
        // 语音音量压到设置值的一半（80 → 40）。
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Speak { volume: 40, .. }
        ));
        assert!(matches!(
            audio_rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
    }

    // ---------------- 免打扰时段（2.6） ----------------

    #[test]
    fn dnd_hours_silence_everything_but_still_count() {
        let (st, audio_rx) = state();
        let (start, end) = window_covering_now();
        *st.settings.lock().unwrap() = Settings {
            dnd_enabled: true,
            dnd_start_min: start,
            dnd_end_min: end,
            ..Settings::default()
        };
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-dnd", "title_hint": "免打扰验收"
            }),
            EventOrigin::Live,
        );
        // 卡片照常弹出（状态已更新）、照常计数。
        assert_eq!(response["accepted"], json!(true));
        assert!(st.current_summary().is_object(), "当前卡片应已入账");
        assert_eq!(st.pending(), 1);
        // 时段内不出声、不念话。
        assert!(matches!(
            audio_rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
    }

    #[test]
    fn dnd_hide_cards_still_counts() {
        let (st, _audio_rx) = state();
        let (start, end) = window_covering_now();
        *st.settings.lock().unwrap() = Settings {
            dnd_enabled: true,
            dnd_start_min: start,
            dnd_end_min: end,
            dnd_hide_cards: true,
            ..Settings::default()
        };
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-dnd-hide", "title_hint": "不弹卡验收"
            }),
            EventOrigin::Live,
        );
        // 卡片不弹，但提醒仍计入待处理清单，托盘列表里找得回。
        assert_eq!(st.pending(), 1);
    }

    #[test]
    fn time_window_supports_midnight_crossing() {
        // 跨零点：22:00–07:00 覆盖深夜与凌晨，不含中午。
        assert!(minute_in_window(22 * 60 + 30, 22 * 60, 7 * 60));
        assert!(minute_in_window(3 * 60, 22 * 60, 7 * 60));
        assert!(!minute_in_window(12 * 60, 22 * 60, 7 * 60));
        // 边界：起点含、终点不含。
        assert!(minute_in_window(23 * 60, 23 * 60, 8 * 60));
        assert!(!minute_in_window(8 * 60, 23 * 60, 8 * 60));
        // 不跨零点的普通窗口。
        assert!(minute_in_window(10 * 60, 9 * 60, 11 * 60));
        assert!(!minute_in_window(12 * 60, 9 * 60, 11 * 60));
        // 起止相同视为空窗口，不误伤一整天。
        assert!(!minute_in_window(5 * 60, 5 * 60, 5 * 60));
    }

    // ---------------- 连响报警（3.8） ----------------

    #[test]
    fn rapid_repeats_fire_alarm_at_threshold() {
        let (st, audio_rx) = state();
        let event = json!({
            "kind": "event", "agent": "workbuddy", "event": "needs_input",
            "session_id": "s-alarm", "title_hint": "连响验收"
        });
        // 第一条：正常出声（提示音 + 语音）。
        st.handle_event(event.clone(), EventOrigin::Live);
        let _ = audio_rx.try_recv().unwrap();
        let _ = audio_rx.try_recv().unwrap();
        // 第 2–4 条重复：只累计次数、更新卡片，不出声。
        for _ in 0..3 {
            st.handle_event(event.clone(), EventOrigin::Live);
        }
        assert!(matches!(
            audio_rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        // 第 5 条：达到阈值，额外放一声急促双响。
        st.handle_event(event.clone(), EventOrigin::Live);
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Alarm { level: 2 }
        ));
        assert!(matches!(
            audio_rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        // 第 6 条起不再重复报。
        st.handle_event(event, EventOrigin::Live);
        assert!(matches!(
            audio_rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
    }

    // ---------------- 无人回应重呼（3.1） ----------------

    #[test]
    fn realert_stops_on_ack_and_session_activity() {
        let (st, _audio_rx) = state();
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-realert", "title_hint": "重呼验收"
            }),
            EventOrigin::Live,
        );
        let rid = response["reminder_id"].as_str().unwrap().to_string();
        let key = "workbuddy|s-realert";
        let seq = st
            .session_seq
            .lock()
            .unwrap()
            .get(key)
            .map(|(seq, _)| *seq)
            .unwrap_or(0);

        // 提醒还在当前卡片与待处理清单上：不该停。
        assert!(!st.realert_finished(&rid, key, seq));

        // 用户点了「知道了」（卡片与待处理清单都清空）：停。
        *st.current.lock().unwrap() = None;
        st.pending.lock().unwrap().clear();
        assert!(st.realert_finished(&rid, key, seq));

        // 该会话有新动态（动态序号变了）：停。
        let next = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "s-realert", "title_hint": "重呼验收新动态"
            }),
            EventOrigin::Live,
        );
        let new_rid = next["reminder_id"].as_str().unwrap().to_string();
        let new_seq = st
            .session_seq
            .lock()
            .unwrap()
            .get(key)
            .map(|(seq, _)| *seq)
            .unwrap_or(0);
        assert_ne!(new_seq, seq, "新事件应推动动态序号");
        assert!(st.realert_finished(&rid, key, seq));
        // 序号没变、提醒还在当前卡片上时不误停。
        assert!(!st.realert_finished(&new_rid, key, new_seq));
    }

    // ---------------- 语音念详情的截断 ----------------

    #[test]
    fn speech_excerpt_takes_exact_chars_without_ellipsis() {
        assert_eq!(speech_excerpt("一二三四五", 3), "一二三");
        assert_eq!(speech_excerpt("短", 30), "短");
        assert_eq!(speech_excerpt("", 30), "");
    }
}
