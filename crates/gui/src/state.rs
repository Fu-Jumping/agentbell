use agentbell_core::event::{agent_display_name, event_label, level_for};
use agentbell_core::{session, util};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

/// 加锁并在前次持锁线程意外崩溃时自动恢复数据，避免单次异常拖垮整个后台。
pub fn lock_or_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => {
            crate::pipe::log("warning: recovered from poisoned mutex");
            poisoned.into_inner()
        }
    }
}

/// 为 `Mutex` 提供带毒化恢复的加锁方法，避免生产代码因 `.lock().unwrap()` 发生连锁崩溃。
pub(crate) trait MutexRecoverExt<T> {
    fn lock_safe(&self) -> MutexGuard<'_, T>;
}

impl<T> MutexRecoverExt<T> for Mutex<T> {
    fn lock_safe(&self) -> MutexGuard<'_, T> {
        lock_or_recover(self)
    }
}

const MAX_MUTE_MINUTES: u64 = 7 * 24 * 60;
use tauri::image::Image;
use tauri::{AppHandle, Manager};

use crate::audio::AudioJob;
use crate::settings::{
    AckScope, AlertStyle, BeepTone, HotkeyBinding, NormalStyle, RealertPace, RealertVoice,
    RepeatCooldown, Settings, SuppressedAlertBehavior, VoiceQueueMode, VoiceScope,
    VoiceSpeechFormat,
};
use tauri_plugin_global_shortcut::Shortcut;

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    /// 待确认的工具确认结构（第 2 波跨进程拆传）：工具名 / 关键参数 / 理由，
    /// 展示端按当前语言现场重拼三语确认句式；旧留底没有这份字段，缺省为
    /// None，保底显示原 message。入账与留底照常带上，历史导出回看仍可重拼。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_confirm: Option<agentbell_core::i18n::ToolConfirm>,
    /// 展示层专用：防窥脱敏标记（true = 正文与项目名已隐藏，第 2 波三语
    /// 协同用）。只在发给窗口的展示副本上设置，入账与留底的原始数据不带
    /// （序列化时 None 整个省略），页面据此明确知道这一屏是脱敏形态。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy_masked: Option<bool>,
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

/// 会话动态序号的保留时长：超过没再动的会话条目清掉，避免表越长越大。
const SESSION_SEQ_TTL: Duration = Duration::from_secs(60 * 60);
/// 内存去重/指纹/会话序号表的上限条数，防止极端高频不同会话撑大内存。
const MAX_TRACKED_KEYS: usize = 2048;

fn enforce_map_cap<V, F>(map: &mut HashMap<String, V>, cap: usize, mut timestamp_of: F)
where
    F: FnMut(&V) -> Instant,
{
    while map.len() >= cap {
        let Some(oldest_key) = map
            .iter()
            .min_by_key(|(_, value)| timestamp_of(value))
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        map.remove(&oldest_key);
    }
}
/// 会议模式时长的默认档（分钟）：托盘菜单出 30 分钟/1 小时/2 小时三项，
/// 旁路送来的非法值回落到这一档（现状 1 小时）。校验见 `clamp_meeting_mins`。
const MEETING_MODE_DEFAULT_MINS: u64 = 60;
// 轻量提示条（4.4）的停留时长：弹出一行通报后自动滑走，秒数由设置的
// 「横条停留」档决定（3/5/8 秒，默认 5＝原有写死的取值，见 settings::bar_linger_secs）。
// 与「停留时长」设置无关——细条是「路过瞥一眼」的形态，不提供常驻档。

/// 回到对话自动清卡（1.3 第 3 条）的轮询间隔：每 2 秒扫一遍会话线索目录。
/// 用户发出新指令后几秒内卡片就该让路；扫的是几十个几百字节的小文件，开销可忽略。
const BACK_TO_CHAT_POLL: Duration = Duration::from_secs(2);

/// 「知道了」二次确认（本次任务 2）的生效窗口：确认态武装后 2 秒内点第二次
/// 才确认清卡，超时由到点定时把按钮还原成「知道了」。生效与否以时间窗口
/// 为准，不依赖定时是否已经跑过——两边不会打架。
const ACK_CONFIRM_WINDOW: Duration = Duration::from_secs(2);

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

/// 卡片窗口当前的展示形态（4.4）：完整卡片按用户设置的位置摆放；
/// 轻量提示条固定贴屏幕底边居中。设置里换了位置时按形态重新安放。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardKind {
    Card,
    Bar,
}

/// 卡片窗口此刻展示的视图形态（第 2 波语言切换重推用）：展示路径各自写入，
/// 收起记 hidden。语言变化时宿主据此决定重推哪一种视图（单卡/横条重画
/// 最后一条、列表整表重推、历史回看重推），不会把列表误画成单卡。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CardView {
    /// 收起（默认）。
    #[default]
    Hidden,
    /// 完整卡片。
    Card,
    /// 底边细横条。
    Bar,
    /// 旧版角落待处理列表。
    List,
    /// 历史回看视图。
    History,
}

/// 确认与跳转动作的来源（三区工作台）：角落卡片侧走旧路——确认会收起右下角
/// 的卡片并刷新旧列表视图；主界面侧走新路——绝不弹出或关闭右下角角落的小
/// 卡片，只刷新托盘角标与常驻指示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiSource {
    /// 右下角角落（卡片 / 细条 / 遮罩 / 旧列表视图）。
    Card,
    /// 主界面（概览 / 列表 / 设置三区工作台）。
    Main,
}

/// 记住的「这个会话上次自动切过去的那扇终端窗口」：
/// hwnd 是系统给窗口编的号（切窗口要用它），process 是所属进程的可执行文件
/// 路径（小写）。重用前会核对窗口还在且进程没换，防止窗口关掉后编号被系统
/// 回收、拿旧编号指到别的新窗口上张冠李戴。仅存进程内存，不落盘。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalWindowMemory {
    pub hwnd: isize,
    pub process: String,
}

/// 全局快捷键动作（本批）：设置页「快捷键」组里可绑定的三个动作，
/// 与 settings.rs 的三个 hotkey_* 字段一一对应，触发时走各自的既有入口
/// （打开待处理列表 / 暂停恢复切换 / 静音切换）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotkeyAction {
    /// 打开待处理列表（与托盘菜单「待处理列表」同一入口）。
    OpenList,
    /// 暂停/恢复切换（与托盘菜单「暂停/恢复（不限时）」同一入口）。
    TogglePause,
    /// 静音切换（与托盘菜单「取消静音/静音 30 分钟」同一套逻辑，默认 30 分钟）。
    ToggleMute,
}

impl HotkeyAction {
    /// 全部动作的固定清单：同步与状态查询按这个顺序遍历。
    pub const ALL: [Self; 3] = [Self::OpenList, Self::TogglePause, Self::ToggleMute];

    /// 设置页与运行流水账里的动作名（hotkey_status 的 JSON 键）。
    pub fn key(self) -> &'static str {
        match self {
            Self::OpenList => "open_list",
            Self::TogglePause => "toggle_pause",
            Self::ToggleMute => "toggle_mute",
        }
    }

    /// 动作对应的设置绑定字段。
    fn binding_of(settings: &Settings, action: Self) -> HotkeyBinding {
        match action {
            Self::OpenList => settings.hotkey_open_list,
            Self::TogglePause => settings.hotkey_toggle_pause,
            Self::ToggleMute => settings.hotkey_toggle_mute,
        }
    }

    /// 触发动作：全部走既有入口，与托盘菜单点了同一项完全一样。
    fn run(self, state: &AppState) {
        match self {
            Self::OpenList => state.open_pending_list(),
            Self::TogglePause => {
                state.toggle_pause();
            }
            Self::ToggleMute => {
                state.toggle_mute();
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct SnoozedEntry {
    pub reminder: Reminder,
    pub token: u64,
    pub wake_at_iso: String,
}

pub struct AppState {
    pub app: OnceLock<AppHandle>,
    pub tray: OnceLock<tauri::tray::TrayIcon>,
    pub current: Mutex<Option<Reminder>>,
    pub last: Mutex<Option<Reminder>>,
    /// 尚未被用户确认的重要提醒（needs_input / 常驻 error）。
    pub pending: Mutex<Vec<Reminder>>,
    /// 暂缓（稍后提醒）队列：到点后重新弹卡与播报，不重复写入历史留底。
    pub snoozed: Mutex<Vec<SnoozedEntry>>,
    pub snooze_seq: Mutex<u64>,
    pub dedup: Mutex<HashMap<String, (Instant, String, u32)>>,
    /// 工作结束（completed）的内容指纹：`{agent}|{session}` → (指纹, 时间)。
    /// `dedup` 只覆盖 5 秒内的连发；本表覆盖更晚到达的同一份最终结果，
    /// 防止重复注册的 Stop/FinalStop、MCP 二次 notify 等造成第二次提醒。
    /// 同一会话的不同最终回复指纹不同，不会被误合并。
    pub completion_fingerprints: Mutex<HashMap<String, (String, Instant)>>,
    pub audio: mpsc::Sender<AudioJob>,
    /// 定时静音的截止时刻；None 表示未静音。
    pub mute_until: Mutex<Option<Instant>>,
    /// 一键暂停（不限时）：与限时静音独立，任一生效都算「静音中」。
    pub paused: Mutex<bool>,
    /// 会议模式截止时刻（时长由托盘菜单选定：30 分钟/1 小时/2 小时）；None 表示未开启。
    pub meeting_until: Mutex<Option<Instant>>,
    /// 托盘默认图标的像素副本：角标在它上面叠加重画后交给托盘换图。
    pub tray_base_icon: OnceLock<(Vec<u8>, u32, u32)>,
    /// 用户设置（弹窗位置、提示音/语音开关、音量、错误提醒开关），改动即落盘。
    pub settings: Mutex<Settings>,
    /// 卡片最近一次锚定用的逻辑尺寸（宽, 高）：设置里换位置时按它重新摆放。
    pub card_size: Mutex<(f64, f64)>,
    /// 卡片窗口当前的展示形态（完整卡片 / 轻量提示条）：换位置时按形态重新安放。
    pub card_kind: Mutex<CardKind>,
    /// 卡片窗口此刻展示的视图（第 2 波语言切换重推用）：单卡/横条/旧列表/
    /// 历史回看/收起，展示路径各自写入（见 win.rs 的 CardView 写入点）。
    pub card_view: Mutex<CardView>,
    /// 轻量条滑走定时的代数：每次展示（含连发更新计数）都重挂一次，
    /// 旧定时到点发现代数已变就自动作废，避免把刚重新展示过的细条提前收走。
    pub bar_epoch: Mutex<u64>,
    /// 完整卡片自动收起定时的代数：连发更新或用户主动「显示最后一条」时作废旧定时。
    pub card_autohide_epoch: Mutex<u64>,
    /// 唤醒配额监控线程立即重扫（改开关或调整间隔时触发）。
    pub quota_notify: tokio::sync::Notify,
    /// 会话动态序号：`agent|session` → (序号, 最近一次动态时间)。
    /// 无人回应重呼用它判断「该会话有新动态」：序号一变就停。
    pub session_seq: Mutex<HashMap<String, (u64, Instant)>>,
    /// 回到对话自动清卡（1.3 第 3 条）：各会话上次见到的「最后一条指令」时刻
    /// （会话线索文件里的 updated_at，由 CLI 的指令钩子在用户发新指令时落盘）。
    /// 轮询对比用：值一变大说明用户刚回到那个对话，清掉它挂着的待处理提醒。
    /// 每轮扫描后整表重置为本次扫到的内容，不随历史无限增长。
    pub prompt_seen: Mutex<HashMap<String, String>>,
    /// 配额用量告警（1.3 第 5 条）：各额度窗口的告警武装状态
    /// （键见 core::usage::state_key，如 `codex|7d`）。启动时从落盘文件读回，
    /// 保证「同一窗口期只各报一次」跨重启仍然成立；每轮评估后写回。
    pub quota_alerts: Mutex<HashMap<String, agentbell_core::usage::WindowAlertState>>,
    /// 历史留底文件（4.6 第一步）：提醒入账时同步追加。
    /// 测试里指到临时文件，避免把测试提醒混进真实历史。
    pub history_file: Mutex<PathBuf>,
    /// 历史留底按保留天数清理（本次任务 1）上次跑的日期：每天首次入账时
    /// 才清一遍过期条目，同一天反复入账不重复扫文件。None 表示本次运行
    /// 还没清过（启动清理会记下当天）。
    pub history_pruned_day: Mutex<Option<chrono::NaiveDate>>,
    /// 边缘光晕（4.2）的定时器代数：每次状态同步都作废旧定时，
    /// 「渐隐后隐藏窗口」「重新点亮」不会互相打架。
    pub glow_epoch: Mutex<u64>,
    /// 悬浮胶囊（4.5）的定时器代数：展开缩回、淡出隐藏共用，逻辑同上。
    pub capsule_epoch: Mutex<u64>,
    /// 全屏聚焦遮罩（4.7）：当前遮着的提醒 id；None 表示遮罩没在展示。
    /// 确认、退回时按它收起窗口，遮罩一次只遮一条，后到的升级覆盖前一条。
    pub mask_shown: Mutex<Option<String>>,
    /// 被用户点遮罩空白退回过的提醒 id：这些条目不再自动重试遮罩（同一条
    /// 退回过就退回过了，反复盖屏只会招人烦）。
    pub mask_backed_out: Mutex<HashSet<String>>,
    /// 自动识别终端窗口（1.3 组 1 第 4 条）：各会话上次自动切过去的窗口
    /// （键 `{agent}|{session_id}`）。重复点击同一会话时优先用它，不再重新猜；
    /// 窗口已关（核对不通过）时重新识别并覆盖。表不主动清理，重启即空。
    pub terminal_windows: Mutex<HashMap<String, TerminalWindowMemory>>,
    /// 「知道了」二次确认（本次任务 2）的武装时刻：第一次点击记下时刻进入
    /// 确认态，窗口内第二次点击才确认；None 表示当前不处于确认态。
    pub ack_armed_at: Mutex<Option<Instant>>,
    /// 二次确认还原定时的代数：重新武装或重新展示都会 +1 作废旧定时，
    /// 旧定时到点发现代数对不上就自动作废（与轻量条滑走同一做法）。
    pub ack_arm_epoch: Mutex<u64>,
    /// 全局快捷键（本批）当前成功注册的键位：动作 → 系统键位。仅存进程内存，
    /// 重启后按设置重挂；设置改动时先解绑旧键再绑新键，即时生效。
    pub hotkey_bound: Mutex<HashMap<HotkeyAction, Shortcut>>,
    /// 全局快捷键（本批）注册失败（键位被系统或其他程序占用）的动作：
    /// 设置页「键位被占用，换个组合」标注的依据。换键位或关开关即清出。
    pub hotkey_failed: Mutex<HashSet<HotkeyAction>>,
    /// 设置窗口的记忆（本次运行期间，不落盘）：上次关闭时的大小位置、是否最大化
    /// 与上次停留的分类页。关掉重开按它恢复，程序重启回默认。
    pub settings_win: Mutex<crate::win::SettingsWinMemory>,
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
            snoozed: Mutex::new(Vec::new()),
            snooze_seq: Mutex::new(0),
            dedup: Mutex::new(HashMap::new()),
            completion_fingerprints: Mutex::new(HashMap::new()),
            audio,
            mute_until: Mutex::new(None),
            paused: Mutex::new(false),
            meeting_until: Mutex::new(None),
            tray_base_icon: OnceLock::new(),
            #[cfg(not(test))]
            settings: Mutex::new(crate::settings::load()),
            #[cfg(test)]
            settings: Mutex::new(crate::settings::Settings::default()),
            card_size: Mutex::new((380.0, 178.0)),
            card_kind: Mutex::new(CardKind::Card),
            card_view: Mutex::new(CardView::Hidden),
            bar_epoch: Mutex::new(0),
            card_autohide_epoch: Mutex::new(0),
            quota_notify: tokio::sync::Notify::new(),
            session_seq: Mutex::new(HashMap::new()),
            prompt_seen: Mutex::new(HashMap::new()),
            #[cfg(not(test))]
            quota_alerts: Mutex::new(agentbell_core::usage::load_quota_states(
                &agentbell_core::usage::quota_state_path(),
            )),
            #[cfg(test)]
            quota_alerts: Mutex::new(HashMap::new()),
            #[cfg(not(test))]
            history_file: Mutex::new(crate::history::history_file()),
            #[cfg(test)]
            history_file: Mutex::new(std::env::temp_dir().join(format!(
                "agentbell-test-default-history-{}.jsonl",
                uuid::Uuid::new_v4()
            ))),
            history_pruned_day: Mutex::new(None),
            glow_epoch: Mutex::new(0),
            capsule_epoch: Mutex::new(0),
            mask_shown: Mutex::new(None),
            mask_backed_out: Mutex::new(HashSet::new()),
            terminal_windows: Mutex::new(HashMap::new()),
            ack_armed_at: Mutex::new(None),
            ack_arm_epoch: Mutex::new(0),
            hotkey_bound: Mutex::new(HashMap::new()),
            hotkey_failed: Mutex::new(HashSet::new()),
            settings_win: Mutex::new(crate::win::SettingsWinMemory::default()),
            self_ref: OnceLock::new(),
        });
        let _ = state.self_ref.set(Arc::downgrade(&state));
        state
    }

    /// 自身的强引用：常驻指示器的到点定时（胶囊缩回、淡出后隐藏窗口）需要
    /// 跨等待持有状态，拿不到（启动极早期）时调用方直接放弃。
    pub fn self_arc(&self) -> Option<Arc<AppState>> {
        self.self_ref.get().and_then(|w| w.upgrade())
    }

    // ---------------- 静音、一键暂停与会议模式 ----------------

    /// 静音（限时或一键暂停）是否生效中；到点的限时静音顺手清掉并刷新托盘。
    pub fn is_muted(&self) -> bool {
        let expired = {
            let mut mute = self.mute_until.lock_safe();
            let muted = mute.map(|until| Instant::now() < until).unwrap_or(false);
            if !muted && mute.is_some() {
                *mute = None;
                true
            } else {
                false
            }
        };
        if expired {
            self.refresh_indicators();
            // 限时静音到点自动解除：主界面的运行状态块同步。
            crate::win::main_refresh(self, "mute");
        }
        if self.paused_active() {
            return true;
        }
        self.mute_until
            .lock_safe()
            .map(|until| Instant::now() < until)
            .unwrap_or(false)
    }

    /// 静音指定分钟（上限 7 天，防溢出与线程崩溃）；0 表示取消静音与一键暂停。返回限时静音剩余秒数。
    pub fn mute_for_minutes(&self, minutes: u64) -> u64 {
        let clamped = minutes.min(MAX_MUTE_MINUTES);
        let until_opt = {
            let mut mute = lock_or_recover(&self.mute_until);
            let now = Instant::now();
            *mute = if clamped == 0 {
                None
            } else {
                clamped
                    .checked_mul(60)
                    .and_then(|secs| now.checked_add(Duration::from_secs(secs)))
            };
            *mute
        };
        let remaining = until_opt
            .map(|until| until.saturating_duration_since(Instant::now()).as_secs())
            .unwrap_or(0);
        if clamped == 0 {
            *lock_or_recover(&self.paused) = false;
        }
        self.refresh_indicators();
        // 主界面的运行状态块与概览控制条同步（静音/暂停变化，产品决定 5/6）。
        crate::win::main_refresh(self, "mute");
        if let (Some(until), Some(state)) = (until_opt, self.self_arc()) {
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(until.saturating_duration_since(Instant::now())).await;
                let cleared = {
                    let mut mute = lock_or_recover(&state.mute_until);
                    if matches!(*mute, Some(t) if t == until) {
                        *mute = None;
                        true
                    } else {
                        false
                    }
                };
                if cleared {
                    state.refresh_indicators();
                    crate::win::main_refresh(&state, "mute");
                }
            });
        }
        remaining
    }

    /// 无参调用时切换：静音中则取消，否则按「快捷静音默认时长」档静音
    /// （第 5 波 quick-mute-duration，默认 30 分钟＝原有写死的时长）。
    /// 全局快捷键与指令通道的无参静音共用本入口；托盘菜单里选定时长的
    /// 静音走各自明确的分钟数，不受本项影响。
    pub fn toggle_mute(&self) -> bool {
        if self.is_muted() {
            self.mute_for_minutes(0);
            false
        } else {
            let mins =
                crate::settings::clamp_quick_mute_mins(self.settings.lock_safe().quick_mute_mins);
            self.mute_for_minutes(u64::from(mins));
            true
        }
    }

    pub fn mute_remaining_secs(&self) -> Option<u64> {
        self.mute_until
            .lock_safe()
            .map(|until| until.saturating_duration_since(Instant::now()).as_secs())
            .filter(|s| *s > 0)
    }

    /// 一键暂停（不限时）当前是否开启。
    pub fn paused_active(&self) -> bool {
        *lock_or_recover(&self.paused)
    }

    /// 显式设置一键暂停开关（IPC `pause` / MCP 工具共用）；状态变化时才刷新托盘与主界面。
    pub fn set_paused(&self, on: bool) -> bool {
        let changed = {
            let mut paused = lock_or_recover(&self.paused);
            let prev = *paused;
            *paused = on;
            prev != on
        };
        if changed {
            self.refresh_indicators();
            crate::win::main_refresh(self, "mute");
        }
        on
    }

    /// 托盘「暂停/恢复（不限时）」总开关：切换一键暂停（不出声、不念话，
    /// 卡片照常弹出并照常计数）；返回切换后的状态。
    pub fn toggle_pause(&self) -> bool {
        let on = {
            let mut paused = lock_or_recover(&self.paused);
            *paused = !*paused;
            *paused
        };
        self.refresh_indicators();
        // 主界面的运行状态块同步（暂停/恢复切换）。
        crate::win::main_refresh(self, "mute");
        on
    }

    /// 会议模式是否生效中；已到点的顺手清掉并刷新托盘。
    pub fn meeting_active(&self) -> bool {
        let (expired, active) = {
            let mut meeting = lock_or_recover(&self.meeting_until);
            let expired = match *meeting {
                Some(until) if Instant::now() < until => false,
                Some(_) => {
                    *meeting = None;
                    true
                }
                None => false,
            };
            (expired, meeting.is_some())
        };
        if expired {
            self.refresh_indicators();
            // 会议模式到点自动恢复：主界面的运行状态块同步。
            crate::win::main_refresh(self, "mute");
        }
        active
    }

    /// 会议模式剩余秒数；未开启或已到点返回 None。
    pub fn meeting_remaining_secs(&self) -> Option<u64> {
        (*lock_or_recover(&self.meeting_until))
            .map(|until| until.saturating_duration_since(Instant::now()).as_secs())
            .filter(|s| *s > 0)
    }

    /// 托盘「会议模式」按选定时长开启（本次任务 5：30 分钟/1 小时/2 小时三档）：
    /// 不出语音、提示音一律换成最轻一档、卡片照常弹出（设置本体不动，「恢复」
    /// 只是恢复发声行为）。开启中点别的时长就换时长重新计时；提前结束走
    /// 菜单里的「关闭会议模式」；到点由定时任务自动恢复。
    pub fn start_meeting_mode(&self, minutes: u64) {
        let mins = clamp_meeting_mins(minutes);
        let Some(until) = mins
            .checked_mul(60)
            .and_then(|secs| Instant::now().checked_add(Duration::from_secs(secs)))
        else {
            return;
        };
        *lock_or_recover(&self.meeting_until) = Some(until);
        self.refresh_indicators();
        // 主界面的运行状态块同步（会议模式开启/换时长）。
        crate::win::main_refresh(self, "mute");
        let Some(state) = self.self_ref.get().and_then(|w| w.upgrade()) else {
            return;
        };
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(until.saturating_duration_since(Instant::now())).await;
            // 在同一把锁内比较并清除，防止覆盖刚延长的新会议模式。
            let cleared = {
                let mut meeting = lock_or_recover(&state.meeting_until);
                if matches!(*meeting, Some(t) if t == until) {
                    *meeting = None;
                    true
                } else {
                    false
                }
            };
            if !cleared {
                return;
            }
            state.refresh_indicators();
            // 会议模式到点自动结束：主界面的运行状态块与概览控制条同步恢复
            //（主界面一直开着时它自己是「被动方」，不推就停在「会议模式中」）。
            crate::win::main_refresh(&state, "mute");
        });
    }

    /// 提前结束会议模式（托盘菜单「关闭会议模式」；未开启时点了只是空动作）。
    pub fn cancel_meeting_mode(&self) {
        if lock_or_recover(&self.meeting_until).take().is_some() {
            self.refresh_indicators();
            // 主界面的运行状态块同步（会议模式关闭）。
            crate::win::main_refresh(self, "mute");
        }
    }

    // ---------------- 全局快捷键（本批） ----------------

    /// 把当前设置里的快捷键绑定与系统注册状态对齐：启动时挂一次，设置改动
    /// 时再挂。每个动作先解绑旧键再绑新键，运行中改键位即时生效；新键位
    /// 被系统或其他程序占用时注册失败，记运行流水账并登记失败（设置页据此
    /// 标注「键位被占用，换个组合」），旧键此时已让出、不再占用。
    /// 键位没变就不动，反复保存不刷流水账；程序没拿到界面句柄（极早期）
    /// 直接放弃，等下次同步。
    pub fn sync_hotkeys(&self) {
        use tauri_plugin_global_shortcut::GlobalShortcutExt;

        let Some(app) = self.app.get() else {
            return;
        };
        let shortcuts = app.global_shortcut();
        let settings = lock_or_recover(&self.settings).clone();

        // 计算所有动作的目标键位，两遍执行：
        // 第一遍先解绑变更或关闭的旧键，第二遍再注册新键，确保两个动作互换组合键时不会冲突。
        let mut to_register: Vec<(HotkeyAction, Shortcut)> = Vec::new();
        for action in HotkeyAction::ALL {
            let binding = HotkeyAction::binding_of(&settings, action);
            let target = if binding.enabled {
                binding.combo.accelerator().and_then(|text| {
                    Shortcut::from_str(text)
                        .map_err(|e| {
                            crate::pipe::log(&format!(
                                "hotkey {} parse {text} failed: {e}",
                                action.key()
                            ));
                        })
                        .ok()
                })
            } else {
                None
            };
            let current = lock_or_recover(&self.hotkey_bound).get(&action).copied();
            let was_failed = lock_or_recover(&self.hotkey_failed).contains(&action);
            if current == target && !was_failed {
                continue;
            }
            if let Some(old) = lock_or_recover(&self.hotkey_bound).remove(&action) {
                let _ = shortcuts.unregister(old);
            }
            lock_or_recover(&self.hotkey_failed).remove(&action);
            if let Some(sc) = target {
                to_register.push((action, sc));
            }
        }

        for (action, sc) in to_register {
            let already_taken = lock_or_recover(&self.hotkey_bound)
                .values()
                .any(|existing| *existing == sc);
            if already_taken {
                lock_or_recover(&self.hotkey_failed).insert(action);
                crate::pipe::log(&format!(
                    "hotkey {} duplicates another bound action",
                    action.key()
                ));
                continue;
            }
            match shortcuts.register(sc) {
                Ok(()) => {
                    lock_or_recover(&self.hotkey_bound).insert(action, sc);
                }
                Err(err) => {
                    lock_or_recover(&self.hotkey_failed).insert(action);
                    crate::pipe::log(&format!(
                        "hotkey {} register failed (key occupied?): {err}",
                        action.key()
                    ));
                }
            }
        }
    }

    /// 按下某个全局快捷键时分发到对应动作；只认我们自己挂上的键位。
    /// 由插件的统一回调调用（只在按下沿触发，松开沿忽略）。
    pub fn dispatch_hotkey(&self, pressed: Shortcut) {
        let action = {
            let bound = self.hotkey_bound.lock_safe();
            bound
                .iter()
                .find(|(_, sc)| **sc == pressed)
                .map(|(action, _)| *action)
        };
        if let Some(action) = action {
            action.run(self);
        }
    }

    /// 设置页「快捷键」各行标注的依据（本批）：动作 → 是否已成功注册。
    /// 开着开关且选了键位但这里返回 false，即键位被系统或其他程序占用。
    pub fn hotkey_status(&self) -> Value {
        let bound = self.hotkey_bound.lock_safe();
        Value::Object(
            HotkeyAction::ALL
                .iter()
                .map(|action| (action.key().to_string(), json!(bound.contains_key(action))))
                .collect(),
        )
    }

    /// 免打扰时段是否生效中：设置开启且当前时间落在时段内。
    /// 时段内不出声、不念话，卡片照常弹出并照常计数（静音优先级仍在其上）。
    fn in_dnd_window(&self) -> bool {
        let s = self.settings.lock_safe();
        s.dnd_enabled && minute_in_window(local_minute_now(), s.dnd_start_min, s.dnd_end_min)
    }

    /// 夜间轻声（安静时段）是否生效中：设置开启且当前时间落在时段内。
    fn in_quiet_window(&self) -> bool {
        let s = self.settings.lock_safe();
        s.quiet_enabled && minute_in_window(local_minute_now(), s.quiet_start_min, s.quiet_end_min)
    }

    /// 免打扰时段是否生效中（公开版，主界面运行状态用）：与发声判断链同一口径。
    pub fn dnd_active(&self) -> bool {
        self.in_dnd_window()
    }

    /// 夜间轻声是否生效中（公开版，主界面运行状态用）：与发声判断链同一口径。
    pub fn quiet_active(&self) -> bool {
        self.in_quiet_window()
    }

    /// 免打扰时段还剩多少秒到窗口结束；未开启或不在时段内返回 None。
    /// 分钟级窗口换算成秒，界面直接拿去倒计时。
    pub fn dnd_remaining_secs(&self) -> Option<u64> {
        if !self.dnd_active() {
            return None;
        }
        let s = self.settings.lock_safe();
        window_remaining_mins(local_minute_now(), s.dnd_start_min, s.dnd_end_min)
            .map(u64::from)
            .map(|mins| mins * 60)
    }

    /// 夜间轻声时段还剩多少秒到窗口结束；未开启或不在时段内返回 None。
    pub fn quiet_remaining_secs(&self) -> Option<u64> {
        if !self.quiet_active() {
            return None;
        }
        let s = self.settings.lock_safe();
        window_remaining_mins(local_minute_now(), s.quiet_start_min, s.quiet_end_min)
            .map(u64::from)
            .map(|mins| mins * 60)
    }

    /// 发声前的公共判断链前段，按优先级从高到低（本次任务 1/2 加入了两个重要例外）：
    /// 静音/一键暂停 → 免打扰时段（带重要例外）→ 全屏感知（带重要例外，3.5）。
    /// 返回 true 表示到这里已经决定「提示音与语音全部跳过」：
    /// - 静音与一键暂停是完全无声的最高级别，无例外；
    /// - 免打扰时段是完全无声的次高级；「时段内重要提醒照常响」开着时，
    ///   待确认与出错（级别 ≥2）放行往下走，轻级别仍在这里静音；
    /// - 全屏感知在「最前面的窗口铺满整块显示器」（会议共享屏幕、全屏视频、
    ///   游戏）时把声音一并跳过——卡片照常弹出，本就不抢焦点，语音绝不在
    ///   会议里念出来；「全屏时重要提醒照常响」开着时同样只压轻级别。
    ///
    /// 只在提醒到达时查一次，不做后台常盯；探不准一律按非全屏处理，
    /// 宁可不静音也不误静音。
    fn sound_fully_suppressed(&self, level: u8) -> bool {
        if self.is_muted() {
            return true;
        }
        let (dnd_bypass, fullscreen_enabled) = {
            let s = self.settings.lock_safe();
            (s.dnd_important_bypass, s.fullscreen_mute)
        };
        if self.in_dnd_window() && !important_bypass_passes(dnd_bypass, level) {
            return true;
        }
        if fullscreen_enabled {
            let fullscreen = crate::win::fullscreen_window_detected();
            let bypass = self.settings.lock_safe().fullscreen_important_bypass;
            if crate::win::fullscreen_suppresses(fullscreen_enabled, fullscreen, bypass, level) {
                crate::pipe::log("suppress sound reason=fullscreen");
                return true;
            }
        }
        false
    }

    /// 离席语音抑制（1.3-2）是否生效：设置开启且最近 N 分钟内有键鼠活动
    /// （用户在场）——只弹卡加提示音、不念话；键鼠空闲超过阈值（视为离席）
    /// 恢复照常念。空闲时长探不准按离席处理（照常念，不误静音）。
    fn presence_voice_suppressed(&self) -> bool {
        let (enabled, idle_mins) = {
            let s = self.settings.lock_safe();
            (s.presence_voice_suppress, s.presence_idle_mins)
        };
        // 开关没开就不做系统查询，别白跑一趟。
        if !enabled {
            return false;
        }
        let suppressed =
            voice_suppressed_by_presence(true, idle_mins, crate::win::input_idle_secs_now());
        if suppressed {
            crate::pipe::log("suppress voice reason=user_active");
        }
        suppressed
    }

    /// 按当前设置发出提示音与语音播报。优先级从高到低：
    /// 静音/一键暂停（完全无声，无例外）→ 免打扰时段（完全无声；「时段内重要
    /// 提醒照常响」开着时待确认/出错放行）→ 全屏感知（提示音与语音全跳过，
    /// 3.5；「全屏时重要提醒照常响」开着时同样只压轻级别）→ 会议模式（不出语音、
    /// 提示音一律最轻）→ 夜间轻声（换最轻星号音、语音音量减半；「时段内重要
    /// 提醒照常响」开着时待确认/出错恢复原声原量）→ 离席语音抑制（只跳过语音，
    /// 1.3-2）→ 正常发声。
    /// 提示音按「助手专属 → 事件档位 → 全局 → 系统默认」的顺序取音（3.4）。
    fn play_alert(&self, agent: &str, level: u8, speech: String) {
        if self.sound_fully_suppressed(level) {
            return;
        }
        let meeting = self.meeting_active();
        // 夜间轻声的重要例外（本次任务 1）：例外开着且级别 ≥2 时恢复原声原量，
        // 不换轻音、不减音量；轻级别仍按轻声处理。
        let quiet = self.in_quiet_window()
            && !important_bypass_passes(self.settings.lock_safe().dnd_important_bypass, level);
        // 会议模式与夜间轻声都把提示音换成最轻一档；会议模式额外不出语音。
        let light = meeting || quiet;
        let (sound, voice, scope) = {
            let s = self.settings.lock_safe();
            (s.sound, s.voice, s.voice_scope)
        };
        if sound {
            let _ = self.audio.send(self.alert_sound_job(agent, level, light));
        }
        let suppress_voice = self.presence_voice_suppressed();
        if voice && !meeting && !suppress_voice && (scope == VoiceScope::All || level >= 2) {
            let (volume, voice_id, rate, interrupt, lang) = {
                let s = self.settings.lock_safe();
                // 夜间轻声：语音音量压到设置值的一半。
                let volume = if quiet {
                    s.voice_volume / 2
                } else {
                    s.voice_volume
                };
                // 播报方式（第 2 波）：选「只念最新一条」时每条语音都带打断
                // 标志——发声通道里排队的旧语音作废，正在念的前一句被打断。
                let interrupt = s.voice_queue_mode == VoiceQueueMode::InterruptLatest;
                let lang = s.ui_language.resolve(crate::lang::system_lang());
                (volume, s.voice_id.clone(), s.voice_rate, interrupt, lang)
            };
            let speak = AudioJob::Speak {
                text: speech,
                volume,
                voice: voice_id,
                rate,
                interrupt,
                // 语种随任务下发（第 4 波）：播放端「系统默认（跟随语言）」
                // 挑人声、Linux 朗读命令选音都按它执行。
                lang,
            };
            // 停顿间隔（第 5 波 sound-voice-gap）：本条提醒刚发了提示音、间隔
            // 档又不是「不停顿」时，把语音推后一小段再念，免得语音盖住提示音
            // 的开头。提示音没发（开关关着）不插停顿；等待由异步任务承担，
            // 发声线程与其余音频任务不受拖慢。默认不停顿，与改动前逐字一致。
            let gap = if sound {
                self.settings.lock_safe().sound_voice_gap.duration()
            } else {
                Duration::ZERO
            };
            self.send_speak_after_gap(speak, gap);
        }
    }

    /// 把语音任务按「提示音→语音」停顿间隔送进音频通道（第 5 波
    /// sound-voice-gap）：间隔为零当场发送（与改动前完全一致）；否则由异步
    /// 任务等满间隔再发——发声线程不被占住，排队的其他音频任务照常处理。
    fn send_speak_after_gap(&self, speak: AudioJob, gap: Duration) {
        if gap.is_zero() {
            let _ = self.audio.send(speak);
            return;
        }
        let audio = self.audio.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(gap).await;
            let _ = audio.send(speak);
        });
    }

    /// 组装一条提示音任务。会议模式与夜间轻声时段一律换成最轻的星号音
    /// （系统默认音的轻档）；否则按「助手专属 → 事件档位专属 → 全局 → 系统默认」
    /// 的顺序取音（3.4）：某个助手配了专属音就优先用它，没配的助手沿用三档
    /// 分事件音，某档没配再退回全局音频，最后退回系统默认音。固定音量只随
    /// 自定义音频下发（2.4），助手专属音也属自定义音频、同样带音量；
    /// 系统默认音没有音量旋钮，下发了也无处生效。
    fn alert_sound_job(&self, agent: &str, level: u8, light: bool) -> AudioJob {
        if light {
            return AudioJob::Sound {
                level: 1,
                file: None,
                volume: None,
            };
        }
        let (file, volume, level) = {
            let s = self.settings.lock_safe();
            let tier = match level {
                2 => s.sound_file_needs_input.clone(),
                3 => s.sound_file_error.clone(),
                _ => s.sound_file_completed.clone(),
            };
            // 每一级先验副本文件还在不在（被手动删掉视为没配过），再往下一级找。
            let file = custom_path(s.agent_sound_files.get(agent).cloned())
                .or_else(|| custom_path(tier))
                .or_else(|| custom_path(s.sound_file.clone()));
            let volume = if file.is_some() {
                s.sound_volume_value()
            } else {
                None
            };
            // 音色档（第 5 波 system-beep-tone）：走系统默认提示音的场合按音色档
            // 换算级别；自定义音频自带音色不受影响，放不出来退回的系统音同样
            // 按音色档出声。
            let level = tone_adjusted_level(level, s.beep_tone);
            (file, volume, level)
        };
        AudioJob::Sound {
            level,
            file,
            volume,
        }
    }

    /// 连响报警：同一提醒短时间重复太多时额外放一声急促的双响。
    /// 与普通提醒同样受静音、免打扰时段、全屏感知约束（重要例外同样按级别
    /// ≥2 放行）；会议模式与夜间轻声降到最轻一档。
    fn play_repeat_alarm(&self, level: u8) {
        if self.sound_fully_suppressed(level) {
            return;
        }
        let sound_on = self.settings.lock_safe().sound;
        if !sound_on {
            return;
        }
        let bypass = lock_or_recover(&self.settings).dnd_important_bypass;
        let light = self.meeting_active()
            || (self.in_quiet_window() && !important_bypass_passes(bypass, level));
        // 音色档（第 5 波 system-beep-tone）：轻声/会议的强制轻音仍优先于音色档。
        let tone = lock_or_recover(&self.settings).beep_tone;
        let level = if light {
            1
        } else {
            tone_adjusted_level(level, tone)
        };
        let _ = self.audio.send(AudioJob::Alarm { level });
    }

    /// 无人回应重呼的提示音：`heavy=false` 重放原提示音（与首次提醒同一取音规则，
    /// 含助手专属音），`heavy=true` 换成最重的错误档系统警告音。
    /// 提示音总开关关闭时不出声；会议模式强制轻音（不可被重要例外绕过）。
    fn play_realert_sound(&self, agent: &str, level: u8, heavy: bool) {
        if self.sound_fully_suppressed(level) {
            return;
        }
        let (sound_on, bypass, tone) = {
            let s = lock_or_recover(&self.settings);
            (s.sound, s.dnd_important_bypass, s.beep_tone)
        };
        if !sound_on {
            return;
        }
        let light = self.meeting_active()
            || (self.in_quiet_window() && !important_bypass_passes(bypass, level));
        if heavy {
            let _ = self.audio.send(AudioJob::Sound {
                level: if light {
                    1
                } else {
                    tone_adjusted_level(3, tone)
                },
                file: None,
                volume: None,
            });
        } else {
            let _ = self.audio.send(self.alert_sound_job(agent, level, light));
        }
    }

    /// 重呼时刻的补念语音（第 5 波 realert-repeat-voice）：只念话、不放提示音
    /// （提示音由重呼自己的任务放）。判断链与 play_alert 的语音支路同口径，
    /// 每次补念都重新复核：静音/一键暂停、免打扰时段（带重要例外）、全屏感知
    /// （带重要例外）、会议模式、离席感知、语音总开关；夜间轻声时段语音音量
    /// 照旧减半。文案按说话时刻的当前设置重新组装——重呼等待期间设置可能
    /// 已换档。重呼只挂重要提醒（级别 ≥2），与「仅重要」的语音范围档天然兼容。
    fn play_realert_voice(&self, reminder: &Reminder) {
        let level = reminder.level;
        if self.sound_fully_suppressed(level) {
            return;
        }
        if self.meeting_active() {
            return;
        }
        if self.presence_voice_suppressed() {
            return;
        }
        let speech = self.build_speech(reminder);
        let quiet = self.in_quiet_window()
            && !important_bypass_passes(self.settings.lock_safe().dnd_important_bypass, level);
        let (voice_on, volume, voice_id, rate, interrupt, lang) = {
            let s = self.settings.lock_safe();
            let volume = if quiet {
                s.voice_volume / 2
            } else {
                s.voice_volume
            };
            let interrupt = s.voice_queue_mode == VoiceQueueMode::InterruptLatest;
            let lang = s.ui_language.resolve(crate::lang::system_lang());
            (
                s.voice,
                volume,
                s.voice_id.clone(),
                s.voice_rate,
                interrupt,
                lang,
            )
        };
        if !voice_on {
            return;
        }
        let _ = self.audio.send(AudioJob::Speak {
            text: speech,
            volume,
            voice: voice_id,
            rate,
            interrupt,
            // 语种随任务下发（第 4 波），与首次播报同一套来源。
            lang,
        });
    }

    /// 无人回应重呼是否该停，只认两个信号：
    /// 1）该会话有新动态（动态序号变了）；
    /// 2）用户已经处理了这条提醒——点了卡片上的「知道了」或列表单条确认之后，
    ///    当前卡片与待处理清单里都不再有它。
    /// 绝不监听全局键盘。
    fn realert_finished(&self, reminder_id: &str, session_key: &str, seq_at_spawn: u64) -> bool {
        if !lock_or_recover(&self.settings).realert {
            return true;
        }
        if lock_or_recover(&self.session_seq)
            .get(session_key)
            .map(|(seq, _)| *seq)
            .unwrap_or(0)
            != seq_at_spawn
        {
            return true;
        }
        let in_current = lock_or_recover(&self.current)
            .as_ref()
            .map(|r| r.id == reminder_id)
            .unwrap_or(false);
        let in_pending = lock_or_recover(&self.pending)
            .iter()
            .any(|r| r.id == reminder_id);
        !(in_current || in_pending)
    }

    /// 给一条已弹出的重要提醒挂上无人回应重呼：按设置的「节奏」档执行
    /// （本次任务 3）——每轮先隔首呼延时重放原提示音，再在本轮末尾换成最重的
    /// 错误档警告音；跑满档位轮数即停止（标准档约 6 分钟、执着档约 7 分半），
    /// 卡片继续挂着。「补念内容」档（第 5 波 realert-repeat-voice）开着时，
    /// 对应时刻顺带再念一遍内容（判断链见 play_realert_voice）。取消信号
    /// 不变：点了「知道了」或该会话有新动态。
    fn spawn_realert(&self, reminder: &Reminder) {
        let Some(state) = self.self_ref.get().and_then(|w| w.upgrade()) else {
            return;
        };
        let key = format!("{}|{}", reminder.agent, reminder.session_id);
        // 捕捉发起时的会话动态序号：此后该会话一旦出现新事件（新动态）就停。
        let seq = self
            .session_seq
            .lock_safe()
            .get(&key)
            .map(|(seq, _)| *seq)
            .unwrap_or(0);
        let id = reminder.id.clone();
        let agent = reminder.agent.clone();
        let level = reminder.level;
        // 补念档在发起时读取；语音文案按每一轮说话时刻的当前设置现场组装。
        let voice_mode = self.settings.lock_safe().realert_voice;
        // 整条提醒的快照：补念的文案要用到标题、项目、详情等，等待期间提醒
        // 可能已被确认、内存里的 current/pending 已清空，快照保证文案拿得到。
        let snapshot = reminder.clone();
        let (first_delay, round_secs, rounds) =
            realert_pace_params(self.settings.lock_safe().realert_pace);
        tauri::async_runtime::spawn(async move {
            for _round in 1..=rounds {
                tokio::time::sleep(first_delay).await;
                if state.realert_finished(&id, &key, seq) {
                    return;
                }
                state.play_realert_sound(&agent, level, false);
                if realert_round_speaks(voice_mode, false) {
                    state.play_realert_voice(&snapshot);
                }
                tokio::time::sleep(round_secs - first_delay).await;
                if state.realert_finished(&id, &key, seq) {
                    return;
                }
                state.play_realert_sound(&agent, level, true);
                if realert_round_speaks(voice_mode, true) {
                    state.play_realert_voice(&snapshot);
                }
            }
        });
    }

    /// 设置页「试听」：只放提示音、不念语音，也不看提示音开关——点了就是要听。
    /// `path` 用于试听刚选好、还没落盘的文件；不传就按当前设置放。
    /// 音量跟随当前设置（2.4）；放不出自定义音时退回的系统提示音不带音量。
    pub fn preview_sound(&self, path: Option<String>) {
        let (chosen, volume, tone) = {
            let s = lock_or_recover(&self.settings);
            (s.sound_file.clone(), s.sound_volume_value(), s.beep_tone)
        };
        // 传入的自定义路径必须位于数据目录 sounds/ 内，防任意路径/UNC 探测。
        let safe_override = path.filter(|p| crate::sound::is_managed_sound_path(p));
        let file = custom_path(safe_override.or(chosen));
        let volume = file.as_ref().and(volume);
        // 试听按当前音色档放系统默认音（第 5 波 system-beep-tone）：听到什么
        // 就是提醒时会响的什么；自定义音频自带音色，级别不影响它。
        let _ = self.audio.send(AudioJob::Sound {
            level: tone_adjusted_level(1, tone),
            file,
            volume,
        });
    }

    /// 设置页「试念一句」：按界面传来的嗓音、语速与音量念一句示例（3.9）。
    /// 参数由设置页直接带上，不等保存落盘就能听到效果；走与提醒语音相同的
    /// 播放通道，也不看语音播报开关——点了就是要听。示例句按当前生效语言出
    /// （第 4 波三语）：试念听到的就是提醒时会听到的语言；嗓音仍是界面所选
    /// 的那一个（即便它属于另一语种也照念不静音不报错，设置页旁有跨语种提示）。
    pub fn preview_voice(&self, voice: Option<String>, rate: i32, volume: u8) {
        use agentbell_core::i18n::{t, Key};
        let lang = self.effective_language();
        let _ = self.audio.send(AudioJob::Speak {
            text: t(Key::VoicePreview, lang).to_string(),
            volume: volume.clamp(0, 100),
            voice,
            rate: rate.clamp(-10, 10),
            // 试念固定完整念完：点了就是要听一句，不参与播报方式的合并打断。
            interrupt: false,
            lang,
        });
    }

    /// 组装语音文案（第 2 波 voice-speech-format；复核第 3 条起按当前语言拼装）：
    /// 按「播报内容」档组句——极简＝「助手名 + 事件话术」；标准（默认，现状）＝
    /// 「助手名 + 事件话术，对话《标题前 20 字》」；含项目名＝开头多念一句
    /// 「在 项目名」，没有真实项目名的提醒（空串、「本机」、「未命名项目」占位）
    /// 自动省略，念法与标准一致。待确认与出错在「语音念详细内容」开着时，末尾
    /// 追加详情的前 30 字——人不在屏幕前时语音是唯一信息通道，只念「需要你确认」
    /// 决定不了要不要起身。整句按当前生效语言出（三语）：事件话术与占位助手名
    /// （通用／智能体）现场翻译，对话标题与详情是外部原文原样念出。
    fn build_speech(&self, reminder: &Reminder) -> String {
        use agentbell_core::i18n::{event_speech_for, t, translate_agent_name, Key, Lang};
        let (format, lang) = {
            let s = self.settings.lock_safe();
            (
                s.voice_speech_format,
                s.ui_language.resolve(crate::lang::system_lang()),
            )
        };
        let status = event_speech_for(&reminder.event, lang);
        let agent = translate_agent_name(lang, &reminder.agent_name);
        // 对话标题截断（第 4 波）：中文与日文按现状 20 字；英文与西班牙语放宽到
        // 约 50 字符并按词边界截断——单词被拦腰截断念出来是乱码，而 20 字符对
        // 欧洲语言句子又太短，信息量不够。
        let title = match lang {
            Lang::En | Lang::Es => speech_word_excerpt(&reminder.title, 50),
            _ => util::truncate(&reminder.title, 20),
        };
        // 模板词条：{0}=助手名、{1}=事件话术、{2}=对话标题、{3}=项目名。
        // 单遍扫描替换，避免标题本身包含 "{3}" 时被后续替换误改。
        let fill = |key: Key, project: Option<&str>| {
            let tpl = t(key, lang);
            let mut out = String::with_capacity(tpl.len() + 64);
            let mut rest = tpl;
            while let Some(pos) = rest.find('{') {
                out.push_str(&rest[..pos]);
                let after = &rest[pos..];
                if let Some(tail) = after.strip_prefix("{0}") {
                    out.push_str(&agent);
                    rest = tail;
                } else if let Some(tail) = after.strip_prefix("{1}") {
                    out.push_str(status);
                    rest = tail;
                } else if let Some(tail) = after.strip_prefix("{2}") {
                    out.push_str(&title);
                    rest = tail;
                } else if let Some(tail) = after.strip_prefix("{3}") {
                    out.push_str(project.unwrap_or(""));
                    rest = tail;
                } else {
                    out.push('{');
                    rest = &after[1..];
                }
            }
            out.push_str(rest);
            out
        };
        let mut speech = match format {
            VoiceSpeechFormat::Minimal => format!("{} {}", agent, status),
            VoiceSpeechFormat::Standard => fill(Key::SpeechFmtStandard, None),
            VoiceSpeechFormat::WithProject => match speech_project_name(&reminder.project) {
                Some(project) => fill(Key::SpeechFmtWithProject, Some(project)),
                None => fill(Key::SpeechFmtStandard, None),
            },
        };
        if reminder.event == "needs_input" || reminder.event == "error" {
            let details = self.settings.lock_safe().voice_details;
            if details && !reminder.message.is_empty() {
                let prefix = if reminder.event == "needs_input" {
                    t(Key::SpeechDetailsConfirm, lang)
                } else {
                    t(Key::SpeechDetailsReason, lang)
                };
                // 详情截断（第 4 波）：中文与日文按现状 30 字；英文与西班牙语放宽到
                // 约 90 字符并按词边界截断，同一套理由——整词念出来才像人话。
                let excerpt = match lang {
                    Lang::En | Lang::Es => speech_word_excerpt(&reminder.message, 90),
                    _ => speech_excerpt(&reminder.message, 30),
                };
                speech.push_str(&match lang {
                    Lang::En | Lang::Es => format!(", {}: {}", prefix, excerpt),
                    _ => format!("，{prefix}{}", excerpt),
                });
            }
        }
        speech
    }

    // ---------------- 自动收起与轻量提示条（2.1 / 2.2 / 4.4） ----------------

    /// 这条提醒以轻量提示条形式展示吗（4.4）：仅普通级别（已完成/普通通报），
    /// 且设置选了「轻量条」；待确认、出错与临时提醒永远走完整卡片。
    pub fn uses_light_bar(&self, reminder: &Reminder) -> bool {
        self.settings.lock_safe().normal_style == NormalStyle::Bar
            && reminder.level == 1
            && !reminder.transient
    }

    /// 这条提醒弹出后多少秒自动收起（0 = 不自动收起）：
    /// 普通提醒与临时卡片按「停留时长」设置；待确认卡片在「待确认也自动收起」
    /// 打开时同样按时长收起；常驻出错卡保持常驻。展示层用它与倒计时细条对齐。
    pub fn auto_hide_secs_for(&self, reminder: &Reminder) -> u32 {
        let s = self.settings.lock_safe();
        if reminder.level == 1 || reminder.transient {
            return s.auto_hide_secs;
        }
        if reminder.event == "needs_input" {
            return if s.needs_input_auto_hide {
                s.auto_hide_secs
            } else {
                0
            };
        }
        0
    }

    /// 只收起当前展示的视图，不动待处理清单：
    /// - 待确认卡片开了自动收起时用它收起卡片——提醒仍留在清单里，
    ///   托盘角标照常计数，托盘列表随时找得回；
    /// - 轻量提示条到点滑走也用它（通报类本就不进清单）。
    ///
    /// 收不收由界面侧判断：当前正以单卡/细条形式展示这一条才收，
    /// 用户正开着待处理列表时不打扰。
    pub fn collapse(&self, id: &str, reason: &str) {
        let is_current = self
            .current
            .lock_safe()
            .as_ref()
            .map(|r| r.id == id)
            .unwrap_or(false);
        if !is_current {
            return;
        }
        crate::pipe::log(&format!("collapse reason={reason} id={id}"));
        *self.current.lock_safe() = None;
        if let Some(app) = self.app.get() {
            if let Some(window) = app.get_webview_window("card") {
                let quoted = serde_json::to_string(id).unwrap_or_else(|_| "\"\"".into());
                let _ = window.eval(format!(
                    "window.agentbellCollapse && window.agentbellCollapse({quoted});"
                ));
            }
        }
    }

    /// 轻量提示条到点自动滑走：每次展示（含连发更新计数）都重挂一次，
    /// 滑走时刻从最后一次展示算起；期间有更新的展示（代数变化）旧定时报废。
    /// 停留秒数取设置的「横条停留」档（形态细节 1），换档对下一次展示生效。
    pub fn arm_bar_autohide(&self, reminder_id: &str) {
        let Some(this) = self.self_ref.get().and_then(|w| w.upgrade()) else {
            return;
        };
        let id = reminder_id.to_string();
        let linger = bar_linger_duration(self.settings.lock_safe().bar_linger_secs);
        let epoch = {
            let mut epoch = self.bar_epoch.lock_safe();
            *epoch += 1;
            *epoch
        };
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(linger).await;
            if *this.bar_epoch.lock_safe() == epoch {
                this.collapse(&id, "bar:slide-away");
            }
        });
    }

    // ---------------- 提醒形式：弹卡片 / Windows 系统通知（4.3） ----------------

    /// 提醒形式是否选了「系统通知」（4.3）：选了它实时提醒一律不再弹自绘卡片，
    /// 改发 Windows 系统通知——待确认与出错也一样，常驻语义由通知中心天然
    /// 留痕接手。入清单、留底、计数、发声判断链都不受影响。
    pub fn uses_system_notification(&self) -> bool {
        self.settings.lock_safe().alert_style == AlertStyle::SystemNotification
    }

    // ---------------- 全屏聚焦遮罩（4.7） ----------------

    /// 给一条已入待处理清单的重要提醒挂上遮罩升级定时：挂满设定的分钟档还没
    /// 人理时，升级为半透明遮罩盖住主屏工作区。定时独立于「无人回应再喊一声」
    /// 的开关（重呼关着遮罩也能开）；确认之后到点的定时自然空转——清单里
    /// 找不到这一条就不遮。
    fn spawn_mask_timer(&self, reminder: &Reminder) {
        let Some(this) = self.self_ref.get().and_then(|w| w.upgrade()) else {
            return;
        };
        let timeout = {
            let s = self.settings.lock_safe();
            Duration::from_secs(u64::from(s.mask_timeout_mins) * 60)
        };
        let armed_at = Instant::now();
        let id = reminder.id.clone();
        let snapshot = reminder.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(timeout).await;
            if this.mask_upgrade_due_for(&id, armed_at, timeout) {
                crate::pipe::log(&format!("mask escalate id={id}"));
                this.mask_show(&snapshot);
            }
        });
    }

    /// 遮罩到点判定（状态版）：把设置开关、免打扰藏卡、待处理清单与退回记录喂给纯逻辑判定。
    fn mask_upgrade_due_for(&self, id: &str, armed_at: Instant, timeout: Duration) -> bool {
        let (enabled, hide_cards) = {
            let s = lock_or_recover(&self.settings);
            (s.mask_enabled, s.dnd_hide_cards)
        };
        if hide_cards && self.in_dnd_window() {
            return false;
        }
        let found = lock_or_recover(&self.pending)
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.level);
        let Some(level) = found else {
            return false;
        };
        let backed_out = lock_or_recover(&self.mask_backed_out).contains(id);
        mask_upgrade_due(enabled, level, true, backed_out, armed_at, timeout)
    }

    /// 升级展示遮罩：中央一张放大确认卡（只有「知道了」「打开对话」两个按钮），
    /// 盖住主屏工作区；记住遮的是哪一条，确认/退回时按它收起。一次只遮一条，
    /// 后到的升级覆盖前一条。
    pub fn mask_show(&self, reminder: &Reminder) {
        *self.mask_shown.lock_safe() = Some(reminder.id.clone());
        crate::win::show_mask(self, reminder);
    }

    /// 确认动作里顺带收起遮罩：遮的正是在确认的那一条才收（dismiss/ack_all
    /// 都走这里，窗口操作在无界面句柄时自动跳过，测试里是纯状态变化）。
    pub fn mask_close_if_showing(&self, id: &str) {
        let showing = {
            let mut shown = self.mask_shown.lock_safe();
            let hit = shown.as_deref() == Some(id);
            if hit {
                *shown = None;
            }
            hit
        };
        if showing {
            crate::win::hide_mask(self);
        }
    }

    /// 全部确认时收起遮罩：遮着哪条都收（待处理清单已清空，遮罩没有理由留着）。
    pub fn mask_close_any(&self) {
        lock_or_recover(&self.mask_backed_out).clear();
        if lock_or_recover(&self.mask_shown).take().is_some() {
            crate::win::hide_mask(self);
        }
    }

    /// 关闭当前正在显示的遮罩，但不清空其他待处理提醒的退回记录（供单条遮罩按钮使用）。
    pub fn mask_close_current(&self) {
        if lock_or_recover(&self.mask_shown).take().is_some() {
            crate::win::hide_mask(self);
        }
    }

    /// 点遮罩任意空白处退回：收起遮罩并记录这一条，之后不再自动重试同一条；
    /// 提醒本身不动，仍留在待处理清单里。返回退回的提醒 id。
    pub fn mask_back_out(&self) -> Option<String> {
        let id = self.mask_shown.lock_safe().take();
        if let Some(id) = &id {
            self.mask_backed_out.lock_safe().insert(id.clone());
            crate::win::hide_mask(self);
        }
        id
    }

    // ---------------- 常驻指示器三件套的统一刷新点（4.1 / 4.2 / 4.5） ----------------

    /// 托盘角标、边缘光晕、悬浮胶囊一起刷新：三者共用同一份常驻状态
    /// （待处理数、最高级别档、是否静音），在提醒入账与确认、静音/暂停/
    /// 会议模式切换的所有状态变化点调用。无界面句柄时各部件自动跳过，
    /// 单元测试与启动极早期都是纯状态变化、不受影响。
    pub fn refresh_indicators(&self) {
        self.refresh_tray();
        crate::indicators::sync(self);
    }

    /// 带新提醒闪烁的版本（入账专用）：悬浮胶囊短暂展开一行标题再缩回（4.5）。
    fn refresh_indicators_flashing(&self, title: &str) {
        self.refresh_tray();
        crate::indicators::sync_flash(self, title);
    }

    /// 静音/一键暂停是否正生效（不含会议模式）：常驻指示三件套共用同一口径——
    /// 角标「灰」、光晕变灰压暗、胶囊变灰都看它。
    pub fn muted_now(&self) -> bool {
        self.paused_active() || self.mute_remaining_secs().is_some()
    }

    /// 待处理清单里有没有出错档的提醒（事件为出错或级别 ≥3）：
    /// 角标转红、光晕转红、胶囊转红的依据。
    pub fn pending_has_error(&self) -> bool {
        self.pending
            .lock_safe()
            .iter()
            .any(|r| r.event == "error" || r.level >= 3)
    }

    /// 重画托盘：悬停文字（待处理数量、静音/暂停/会议模式的剩余时间）与角标图标
    /// 一起刷新。提醒入账与确认、静音/暂停/会议模式切换时调用。
    pub fn refresh_tray(&self) {
        let Some(tray) = self.tray.get() else {
            return;
        };
        let _ = tray.set_tooltip(Some(self.tray_status_text()));
        let Some((rgba, width, height)) = self.tray_base_icon.get() else {
            return;
        };
        let image = match self.tray_badge_kind() {
            None => Image::new_owned(rgba.clone(), *width, *height),
            Some(badge) => {
                let drawn = draw_tray_badge(rgba, *width, *height, badge, self.pending());
                Image::new_owned(drawn, *width, *height)
            }
        };
        let _ = tray.set_icon(Some(image));
    }

    /// 托盘悬停文字（五语本地化，简中保持与既有文案逐字一致）：
    /// 待处理数量常驻可见；静音/一键暂停/会议模式显示各自的剩余时间。
    fn tray_status_text(&self) -> String {
        use agentbell_core::i18n::{t, t1, Key, Lang};
        let lang = self.effective_language();
        let pending = self.pending();
        if lang == Lang::ZhCn {
            let count = if pending > 0 {
                format!("，{pending} 条待处理")
            } else {
                String::new()
            };
            return if self.paused_active() {
                format!("AgentBell（已暂停提醒，不限时{count}）")
            } else if let Some(secs) = self.mute_remaining_secs() {
                format!(
                    "AgentBell（静音中，剩余约 {} 分钟{count}）",
                    secs.div_ceil(60)
                )
            } else if let Some(secs) = self.meeting_remaining_secs() {
                format!(
                    "AgentBell（会议模式，剩余约 {} 分钟{count}）",
                    secs.div_ceil(60)
                )
            } else if pending > 0 {
                format!("AgentBell（{pending} 条待处理）")
            } else {
                "AgentBell".to_string()
            };
        }
        let sep = t(Key::TrayTipSep, lang);
        let mut parts: Vec<String> = Vec::new();
        if self.paused_active() {
            parts.push(t(Key::TrayTipPaused, lang).to_string());
        } else if let Some(secs) = self.mute_remaining_secs() {
            parts.push(t1(Key::TrayTipMuted, lang, &secs.div_ceil(60).to_string()));
        } else if let Some(secs) = self.meeting_remaining_secs() {
            parts.push(t1(
                Key::TrayTipMeeting,
                lang,
                &secs.div_ceil(60).to_string(),
            ));
        }
        if pending > 0 {
            parts.push(t1(Key::TrayTipPending, lang, &pending.to_string()));
        }
        if parts.is_empty() {
            "AgentBell".to_string()
        } else {
            let (open, close) = match lang {
                Lang::En | Lang::Es => (" (", ")"),
                _ => ("（", "）"),
            };
            format!("AgentBell{open}{}{close}", parts.join(sep))
        }
    }

    /// 当前角标着色：无待处理返回 None（还原默认图标）；
    /// 静音/一键暂停 → 灰；有待处理的出错提醒 → 红；只有待确认 → 琥珀。
    /// 判定委托给常驻指示器的唯一判定源（indicators::resident_tier），
    /// 三件套的颜色口径天然一致；设置里关掉角标则还原默认图标。
    fn tray_badge_kind(&self) -> Option<TrayBadge> {
        if !self.settings.lock_safe().indicator_tray_badge {
            return None;
        }
        crate::indicators::resident_tier(self.pending(), self.pending_has_error(), self.muted_now())
            .map(Self::badge_of)
    }

    /// 常驻档 → 角标档：两者一一对应，完成档（绿）在当前口径下不会出现
    /// （完成通报不进待处理清单），映射兜到琥珀以防万一。
    fn badge_of(tier: crate::indicators::ResidentTier) -> TrayBadge {
        match tier {
            crate::indicators::ResidentTier::Completed => TrayBadge::NeedsInput,
            crate::indicators::ResidentTier::NeedsInput => TrayBadge::NeedsInput,
            crate::indicators::ResidentTier::Error => TrayBadge::Error,
            crate::indicators::ResidentTier::Muted => TrayBadge::Muted,
        }
    }

    // ---------------- 历史留底与回看（4.6 第一步） ----------------

    /// 历史留底按保留天数清理（本次任务 1）的每日门槛（纯逻辑）：上次清理日
    /// 不是今天才需要清，同一天里反复入账不重复扫文件。
    fn needs_daily_prune(last: Option<chrono::NaiveDate>, today: chrono::NaiveDate) -> bool {
        last != Some(today)
    }

    /// 程序启动时的留底清理（本次任务 1）：按当前设置的保留天数清一次过期
    /// 条目，并记下当天——之后每天首次入账再清。清理动作（含没清到东西的）
    /// 都写运行流水账。
    pub fn history_prune_at_startup(&self) {
        self.history_prune_expired("startup");
    }

    /// 按设置的保留天数清理留底过期条目；「保留提醒历史」开关关着时整个
    /// 不动（已有留底文件保持原样，不主动清空）。返回清理掉的条数。
    fn history_prune_expired(&self, trigger: &str) -> usize {
        let (keep, days) = {
            let s = lock_or_recover(&self.settings);
            (s.history_keep, s.history_keep_days)
        };
        if !keep {
            return 0;
        }
        let path = lock_or_recover(&self.history_file).clone();
        let removed = crate::history::prune_expired(&path, days);
        *lock_or_recover(&self.history_pruned_day) = Some(chrono::Local::now().date_naive());
        crate::pipe::log(&format!(
            "history prune trigger={trigger} days={days} removed={removed}"
        ));
        removed
    }

    /// 提醒入账：同步追加写一条历史留底（单独的历史文件，与诊断流水账分开）。
    /// 开关关掉则停止新增留底（已有文件不动）；写进文件前按「留底说明截断」
    /// 档收紧说明——只影响留底文件内容，卡片展示与语音播报用的是内存里的
    /// 原始提醒，不受影响。每天首次入账顺手跑一次保留天数清理。
    fn history_append(&self, reminder: &Reminder) {
        let (keep, truncate) = {
            let s = self.settings.lock_safe();
            (s.history_keep, s.history_message_truncate)
        };
        if !keep {
            // 关掉开关：不再新增留底，已有留底文件保持原样（不主动清空，
            // 保留天数清理也一并停）；想清空就点设置页的「清空历史记录」。
            crate::pipe::log(&format!(
                "suppress history id={} reason=keep_off",
                reminder.id
            ));
            return;
        }
        // 每日一次的过期清理（本次任务 1）：今天还没清过就先清，再落这一条。
        let today = chrono::Local::now().date_naive();
        let due = {
            let mut pruned = self.history_pruned_day.lock_safe();
            let due = Self::needs_daily_prune(*pruned, today);
            if due {
                *pruned = Some(today);
            }
            due
        };
        if due {
            self.history_prune_expired("daily");
        }
        let mut stored = reminder.clone();
        stored.message = truncate.apply_to_message(&stored.message);
        let path = self.history_file.lock_safe().clone();
        crate::history::append_to(&path, &stored);
    }

    /// 历史回看条目：最新的在前，最多取文件里最新的 200 条。
    pub fn history_entries(&self) -> Vec<Reminder> {
        let path = self.history_file.lock_safe().clone();
        crate::history::entries_from(&path)
    }

    /// 全量历史条目（第 8 波 history-export 导出用）：与回看同一份重定向
    /// 路径（测试可指进临时目录），但不受回看 200 条上限约束，按文件写入序
    /// （旧→新）返回。
    pub fn history_all_entries(&self) -> Vec<Reminder> {
        let path = self.history_file.lock_safe().clone();
        crate::history::all_entries(&path)
    }

    /// 设置页「清空历史记录」（第 4 波）：安全清空留底文件内容，返回清掉的
    /// 条数。只动留底文件：设置、内存里的待处理列表、诊断流水账一概不动；
    /// 「保留提醒历史」开关开着与否也不影响——用户显式点了就是要清。
    /// 清空期间到达的新提醒照常留底，与追加写共用同一把进程内写锁，
    /// 不会把文件写花。动作（含没清到东西的）写运行流水账。
    pub fn history_clear(&self) -> usize {
        let path = self.history_file.lock_safe().clone();
        let cleared = crate::history::clear_file(&path);
        crate::pipe::log(&format!("history clear removed={cleared}"));
        // 主界面的历史记录页签同步变空（清空历史，三区工作台）。
        if cleared > 0 {
            crate::win::main_refresh(self, "history");
        }
        cleared
    }

    /// 按 id 找回一条历史记录（回看里点击条目回到对应对话时用）。
    pub fn history_find(&self, id: &str) -> Option<Reminder> {
        let path = self.history_file.lock_safe().clone();
        crate::history::find_in(&path, id)
    }

    /// 托盘「历史提醒」入口（三区工作台）：统一落到主界面「列表 · 历史记录」
    /// 页签。设置页「打开历史记录」按钮也走这里；没有界面句柄（启动极早期）
    /// 时退回角落旧回看视图，行为不变。
    pub fn open_history(&self) {
        if let Some(app) = self.app.get() {
            crate::win::open_main(app, Some("list"), Some("history"));
            return;
        }
        crate::win::show_history(self);
    }

    /// 实时提醒的出声（第 1 波从正常路径抽出，供被压住时的「保留原卡但照常
    /// 出声」档复用）：迟到超过上限的只弹卡不读出——正常送达在数秒内，迟到
    /// 几分钟的多半是宿主积压后的补投，此时读出来已是旧闻；其余按提醒构造
    /// 话术并放提示音与语音。
    fn play_live_voice(&self, reminder: &Reminder, level: u8) {
        let age_secs = occurred_age_secs(&reminder.occurred_at);
        if age_secs > LIVE_VOICE_MAX_AGE_SECS {
            crate::pipe::log(&format!(
                "suppress stale voice id={} age_secs={age_secs}",
                reminder.id
            ));
            return;
        }
        let speech = self.build_speech(reminder);
        self.play_alert(&reminder.agent, level, speech);
    }

    pub fn handle_event(&self, payload: Value, origin: EventOrigin) -> Value {
        let agent = str_field(&payload, "agent")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| "generic".to_string());
        let mut event = str_field(&payload, "event")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| "notify".to_string());
        if !matches!(
            event.as_str(),
            "completed" | "needs_input" | "error" | "notify" | "usage"
        ) {
            event = "notify".into();
        }

        let id = payload
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

        // 按助手关闭提醒（2.7）：关掉的助手一切提醒在入账最前面就滤掉——
        // 不弹卡、不出声、不计数，也不写历史留底；重呼、连响报警、托盘角标
        // 计数都在入账之后才发生，随之自然不存在。
        if self
            .settings
            .lock_safe()
            .muted_agents
            .iter()
            .any(|muted| muted == agent.as_str())
        {
            crate::pipe::log(&format!(
                "suppress event agent={agent} id={id} reason=agent_muted"
            ));
            return json!({
                "v": 1,
                "id": id,
                "ok": true,
                "accepted": false,
                "suppressed": true,
                "reason": "agent_muted"
            });
        }

        // 错误型提醒默认静默：写代码时命令失败、工具重试属于常态，逐条弹卡只是噪音。
        // 卡片、提示音、语音、待处理计数一律不动，只在设置里打开「运行出错时弹卡片」后才照常提醒。
        if event == "error" && !self.settings.lock_safe().notify_errors {
            crate::pipe::log(&format!(
                "suppress error agent={agent} id={id} reason=errors_off"
            ));
            return json!({
                "v": 1,
                "id": id,
                "ok": true,
                "accepted": false,
                "suppressed": true,
                "reason": "error_alerts_disabled"
            });
        }

        // 按提醒类型开关（第 1 波）：任务完成与普通通报各一个接收开关，关掉的
        // 类型在入账最前面就滤掉——不弹卡、不出声、不计数、不留底，与上面的
        // 错误开关同一语义。待确认是核心提醒保持常开；配额用量告警（usage）由
        // 自身开关控制、不受这两个开关影响；设置页的测试提醒不走入账，同样不受影响。
        if event == "completed" && !self.settings.lock_safe().notify_completed {
            crate::pipe::log(&format!(
                "suppress event id={id} reason=completed_alerts_disabled"
            ));
            return json!({
                "v": 1,
                "id": id,
                "ok": true,
                "accepted": false,
                "suppressed": true,
                "reason": "completed_alerts_disabled"
            });
        }
        if event == "notify" && !self.settings.lock_safe().notify_notify {
            crate::pipe::log(&format!(
                "suppress event id={id} reason=notify_alerts_disabled"
            ));
            return json!({
                "v": 1,
                "id": id,
                "ok": true,
                "accepted": false,
                "suppressed": true,
                "reason": "notify_alerts_disabled"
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

        // 同类提醒冷却（1.3 第 9 条）：默认关时沿用 5 秒连发合并的现状；
        // 选了 1/5 分钟档，整个冷却期内同类事件一律不重复弹卡，只并入已有
        // 那条的重复计数。与连响报警互补：冷却压住的是连环弹卡，重复计数
        // 照常累计，报警在累计到阈值时照常触发，两者各自独立生效。
        let (merge_window, entry_ttl) = cooldown_windows(self.settings.lock_safe().repeat_cooldown);
        let mut dedup = lock_or_recover(&self.dedup);
        dedup.retain(|_, (at, _, _)| now.duration_since(*at) < entry_ttl);
        if let Some((at, reminder_id, count)) = dedup.get_mut(&key) {
            if now.duration_since(*at) < merge_window {
                *count += 1;
                let reminder_id = reminder_id.clone();
                let count = *count;
                drop(dedup);
                // 连响报警：同一提醒重复累计到阈值档（3/5/10 次，默认 5）时额外放一声急促双响。
                if rapid_repeat_hits(
                    count,
                    lock_or_recover(&self.settings).rapid_repeat_threshold,
                ) {
                    self.play_repeat_alarm(level_for(&event));
                }
                // 先在锁内更新计数并克隆副本，释放 self.current 锁后再调用窗口展示，防止跨线程死锁！
                let updated_current = {
                    let mut current = lock_or_recover(&self.current);
                    if let Some(reminder) = current.as_mut() {
                        if reminder.id == reminder_id {
                            reminder.duplicates = count;
                            Some(reminder.clone())
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                };
                if let Some(reminder) = updated_current {
                    let hide_card =
                        self.in_dnd_window() && lock_or_recover(&self.settings).dnd_hide_cards;
                    if !hide_card && !self.uses_system_notification() {
                        crate::win::show_reminder(self, &reminder);
                    }
                }
                if count > 1 {
                    {
                        let mut pending = lock_or_recover(&self.pending);
                        if let Some(pending_reminder) =
                            pending.iter_mut().find(|r| r.id == reminder_id)
                        {
                            pending_reminder.duplicates = count;
                        }
                    }
                    let mut snoozed = lock_or_recover(&self.snoozed);
                    if let Some(entry) = snoozed.iter_mut().find(|e| e.reminder.id == reminder_id) {
                        entry.reminder.duplicates = count;
                    }
                }
                crate::win::main_refresh(self, "reminder");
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
        // 项目名优先取载荷里直接给的（配额用量告警这类没有工作目录的内部提醒
        // 自报「本机」）；没有再从工作目录取末级目录名。
        let project = str_field(&payload, "project")
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                if cwd.is_empty() {
                    "未命名项目".to_string()
                } else {
                    util::project_name(&cwd)
                }
            });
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

        // 自动识别终端窗口（1.3 组 1 第 4 条）：落点只剩「打开目录」的会话
        // （在终端里跑的助手），点击时会先自动找终端窗口切过去、找不到候选
        // 再退到打开目录，按钮文案按可达的最高档「打开窗口」表述。设置关掉、
        // 或会话跑在自家图形窗口里的助手（DSH、Trae 等，识别必然张冠李戴）
        // 不参与，维持目录档的现状文案。
        let resolved_tier = agentbell_core::handoff::resolve(&agent, &session_id, &cwd)
            .map(|target| target.tier().to_string());
        let handoff = match resolved_tier.as_deref() {
            Some("directory")
                if self.settings.lock_safe().auto_detect_terminal
                    && agentbell_core::termwin::agent_runs_in_terminal(&agent) =>
            {
                "app".to_string()
            }
            other => other.unwrap_or_default().to_string(),
        };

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
            handoff,
            message,
            occurred_at,
            duplicates: 1,
            transient: bool_field(&payload, "transient"),
            // 工具确认结构（第 2 波拆传）：载荷带了就解析带上（坏结构当没有，
            // 保底显示原 message），旧事件不带即为 None。
            tool_confirm: payload
                .get("tool_confirm")
                .and_then(|v| serde_json::from_value(v.clone()).ok()),
            privacy_masked: None,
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

        // 按项目目录屏蔽（第 1 波）：清单里的项目一切提醒在入账前就滤掉——
        // 不弹卡、不出声、不计数、不留底，与「按助手屏蔽」同一语义。判定按
        // 归一化后的目录写法比对（大小写、斜杠方向、尾斜杠都算同一个目录）；
        // 没有工作目录的提醒（配额用量告警等内部通报）不受影响。
        {
            let muted_projects = self.settings.lock_safe().muted_projects.clone();
            if crate::settings::project_dir_muted(&muted_projects, &reminder.cwd) {
                crate::pipe::log(&format!(
                    "suppress event id={} reason=project_muted cwd={}",
                    reminder.id, reminder.cwd
                ));
                return json!({
                    "v": 1,
                    "id": id,
                    "ok": true,
                    "accepted": false,
                    "suppressed": true,
                    "reason": "project_muted"
                });
            }
        }

        // 按关键词屏蔽（第 6 波 mute-keywords）：标题或说明里带屏蔽词的提醒在
        // 入账前就滤掉——不弹卡、不出声、不计数、不留底，命中只记运行流水账。
        // 不区分大小写；清单为空时这一步是空判断，行为与改动前完全一致。
        // 关键词过滤放在项目屏蔽之后：二者同为入账前的清单过滤，先目录后词面。
        {
            let muted_keywords = self.settings.lock_safe().muted_keywords.clone();
            if let Some(hit) = crate::settings::muted_keyword_hit(
                &muted_keywords,
                &reminder.title,
                &reminder.message,
            ) {
                crate::pipe::log(&format!(
                    "suppress event id={} reason=keyword_muted keyword={hit}",
                    reminder.id
                ));
                return json!({
                    "v": 1,
                    "id": id,
                    "ok": true,
                    "accepted": false,
                    "suppressed": true,
                    "reason": "keyword_muted"
                });
            }
        }

        // 忙碌阈值提醒（1.3 第 1 条）：任务从「用户发新指令」到提醒相隔不足
        // 阈值的轻级别提醒（已完成/普通通报）整体跳过——不弹卡、不出声、
        // 不计入待处理，也不算会话新动态（见下）。开始信号取本会话线索里的
        // updated_at：指令钩子在用户每次发新指令时落盘，它就是这轮任务的起点；
        // 没接指令钩子的助手（DSH、MCP 直连等）取不到信号，照常提醒。
        {
            let (skip_on, threshold_secs) = {
                let s = self.settings.lock_safe();
                (s.small_task_skip, s.small_task_threshold_secs)
            };
            let elapsed = cached
                .as_ref()
                .and_then(|h| turn_elapsed_secs(&h.updated_at, &reminder.occurred_at));
            if small_task_skipped(skip_on, threshold_secs, level, elapsed) {
                // 历史留底照写（翻旧账保持完整），其余一律不动。
                self.history_append(&reminder);
                crate::pipe::log(&format!(
                    "suppress small_task id={} elapsed_secs={} threshold_secs={threshold_secs}",
                    reminder.id,
                    elapsed.unwrap_or_default()
                ));
                return json!({
                    "v": 1,
                    "id": id,
                    "ok": true,
                    "accepted": false,
                    "suppressed": true,
                    "reason": "small_task"
                });
            }
        }

        // 过滤全部通过后才登记内容指纹与去重窗口，避免被屏蔽/小任务跳过的事件留下幽灵 ID 吞掉后续合法提醒。
        if event == "completed" {
            let fp = completion_fingerprint(
                str_field(&payload, "message").unwrap_or(""),
                str_field(&payload, "title_hint"),
            );
            if let Some(fp) = fp {
                let fp_key = format!("{agent}|{session_id}");
                let duplicate = {
                    let mut ledger = lock_or_recover(&self.completion_fingerprints);
                    ledger.retain(|_, (_, at)| now.duration_since(*at) < COMPLETION_DEDUP_TTL);
                    if ledger
                        .get(&fp_key)
                        .map(|(prev, _)| prev == &fp)
                        .unwrap_or(false)
                    {
                        true
                    } else {
                        if !ledger.contains_key(&fp_key) {
                            enforce_map_cap(&mut ledger, MAX_TRACKED_KEYS, |(_, at)| *at);
                        }
                        ledger.insert(fp_key, (fp, now));
                        false
                    }
                };
                if duplicate {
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
            }
        }
        {
            let mut dedup = lock_or_recover(&self.dedup);
            dedup.retain(|_, (at, _, _)| now.duration_since(*at) < entry_ttl);
            if !dedup.contains_key(&key) {
                enforce_map_cap(&mut dedup, MAX_TRACKED_KEYS, |(at, _, _)| *at);
            }
            dedup.insert(key, (now, id.clone(), 1));
        }

        // 会话动态序号 +1：任何被接受的新事件都算该会话的新动态，
        // 停掉这个会话上仍在等待的「无人回应重呼」。冷却窗口内被合并的
        // 重复连发与重复的同一份完成回复不算（那是提醒自己又来了一遍，不是新动态）；
        // 被忙碌阈值跳过的小任务也不算——用户根本看不到它，不该因此停掉重呼，
        // 所以这一步放在上面的阈值判定之后。
        let session_key = format!("{agent}|{session_id}");
        {
            let mut seq = self.session_seq.lock_safe();
            seq.retain(|_, (_, at)| now.duration_since(*at) < SESSION_SEQ_TTL);
            if !seq.contains_key(&session_key) {
                enforce_map_cap(&mut seq, MAX_TRACKED_KEYS, |(_, at)| *at);
            }
            let entry = seq.entry(session_key.clone()).or_insert((0, now));
            entry.0 += 1;
            entry.1 = now;
        }

        // 历史留底（4.6 第一步）：提醒入账即同步追加一条完整记录到独立的历史文件
        // （实时与启动补发都算入账）。被去重挡住的连发与重复完成回复不追加——
        // 那是同一条提醒又来了一遍；被「错误提醒默认关」挡住的出错不追加——
        // 它没有入账，卡片、声音、计数都不沾。
        self.history_append(&reminder);

        let suppressed_by = {
            let current = self.current.lock_safe();
            current
                .as_ref()
                .filter(|existing| existing.level >= 2 && existing.level > level)
                .map(|existing| existing.id.clone())
        };
        if let Some(pending_id) = suppressed_by {
            // 重要卡挂着时后到提醒的处理（第 1 波）：默认静音压住（现状），
            // 可选「保留原卡但照常出声」或「新提醒直接顶上屏」。同级别或更高级
            // 的新提醒本来就不命中压制条件，任何档位都照常顶上屏，不受影响。
            let (play_sound, replace) =
                suppressed_alert_handling(self.settings.lock_safe().suppressed_alert);
            if !replace {
                crate::pipe::log(&format!(
                    "suppress level={level} id={} behind pending={pending_id} sound={play_sound}",
                    reminder.id
                ));
                // 被压住的常驻重要提醒同样计入未确认清单，并照常挂上无人回应重呼与超时遮罩定时。
                if reminder.level >= 2 && !reminder.transient {
                    self.push_pending(reminder.clone());
                    let hide_card =
                        self.in_dnd_window() && lock_or_recover(&self.settings).dnd_hide_cards;
                    if !hide_card {
                        if origin == EventOrigin::Live && lock_or_recover(&self.settings).realert {
                            self.spawn_realert(&reminder);
                        }
                        if lock_or_recover(&self.settings).mask_enabled {
                            self.spawn_mask_timer(&reminder);
                        }
                    }
                } else {
                    // 被压住的轻级别提醒不进清单（push_pending 不会跑），但
                    // 历史留底已经写了——主界面的「历史记录」「按助手与项目」
                    // 页签也要看得到它，这里补推一次刷新。
                    crate::win::main_refresh(self, "reminder");
                }
                // 「保留原卡但照常出声」档：卡片仍让位给重要提醒，声音照常放
                // （补发的旧闻只入账不出声，与正常路径同一口径）。
                if play_sound && origin == EventOrigin::Live {
                    self.play_live_voice(&reminder, level);
                }
                return json!({
                    "v": 1,
                    "id": id,
                    "ok": true,
                    "accepted": true,
                    "suppressed": true,
                    "sound_played": play_sound,
                    "pending_reminder": pending_id
                });
            }
            crate::pipe::log(&format!(
                "replace level={level} id={} behind pending={pending_id}",
                reminder.id
            ));
            // 「新提醒直接顶上屏」档：不在这里返回，直接走下面的正常弹卡流程；
            // 原重要提醒已在其被展示时计入待处理清单，留在那里随时找回。
        }

        *self.current.lock_safe() = Some(reminder.clone());
        *self.last.lock_safe() = Some(reminder.clone());
        if level >= 2 && !reminder.transient {
            self.push_pending(reminder.clone());
        }

        // 免打扰时段可选「连卡片也不弹」：只跳过展示，入账照旧，托盘列表仍能找回。
        let hide_card = self.in_dnd_window() && self.settings.lock_safe().dnd_hide_cards;
        if !hide_card {
            crate::win::show_reminder(self, &reminder);
        }

        // 无人回应重呼：重要提醒（待确认/常驻出错）弹卡后若没人理，按轮次重放提示音。
        // 只对实时事件生效：启动补发的是旧闻，翻待处理清单即可，不必出声催。
        if origin == EventOrigin::Live
            && level >= 2
            && !reminder.transient
            && self.settings.lock_safe().realert
            && !hide_card
        {
            self.spawn_realert(&reminder);
        }

        // 全屏聚焦遮罩（4.7）：重要提醒挂满设定分钟还没人理时的最后通牒，与
        // 重呼组成升级链「首呼重放 → 加重警告音 → 满轮数停（节奏档见设置）→（可选）超时
        // 遮罩」。定时独立于重呼开关（重呼关着遮罩也能开）；启动补发同样挂
        // 定时——积压的重要提醒一直没人确认，遮罩保证回来第一眼撞见。免打扰
        // 选了「连卡片也不弹」的用户要的是清净，遮罩这种更强的弹出同样不出。
        if level >= 2 && !reminder.transient && !hide_card && self.settings.lock_safe().mask_enabled
        {
            self.spawn_mask_timer(&reminder);
        }

        if origin == EventOrigin::Live {
            self.play_live_voice(&reminder, level);
        }

        // 到期自动收起（2.1 / 2.2）：普通提醒与临时提醒（工具执行失败）按设置的
        // 停留时长收起（0 = 不自动收起，点掉才走）；待确认卡片在「待确认也自动收起」
        // 打开时到点只收起卡片——提醒仍留在待处理清单里，托盘角标照常计数。
        // 轻量条形态由展示层自己的 5 秒滑走定时负责，这里不重复挂；系统通知形式
        // （4.3）没有卡片可收，也不挂；免打扰「连卡片也不弹」时没展示就无所谓
        // 收起，同样不挂。
        let auto_secs = self.auto_hide_secs_for(&reminder);
        // 每次展示新卡片都递增自动收起代数，作废上一张或同 ID 旧定时。
        let autohide_epoch = {
            let mut ep = lock_or_recover(&self.card_autohide_epoch);
            *ep += 1;
            *ep
        };
        if auto_secs > 0
            && !hide_card
            && !self.uses_light_bar(&reminder)
            && !self.uses_system_notification()
        {
            let collapse_only = reminder.event == "needs_input" && !reminder.transient;
            if let Some(this) = self.self_ref.get().and_then(|w| w.upgrade()) {
                let reminder_id = reminder.id.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(auto_secs as u64)).await;
                    if *lock_or_recover(&this.card_autohide_epoch) != autohide_epoch {
                        return;
                    }
                    if collapse_only {
                        this.collapse(&reminder_id, "auto-hide:needs_input");
                    } else {
                        this.dismiss(&reminder_id, "auto-hide");
                    }
                });
            }
        }

        // 主界面的待处理列表与概览同步（新提醒入账，三区工作台）。
        crate::win::main_refresh(self, "reminder");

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
        let mut pending = self.pending.lock_safe();
        // 同一会话同一事件的旧条目先移除，保留最新一条并累计次数。
        let (agent, session, event) = (
            reminder.agent.clone(),
            reminder.session_id.clone(),
            reminder.event.clone(),
        );
        let same = |r: &Reminder| r.agent == agent && r.session_id == session && r.event == event;
        if let Some(existing) = pending.iter().find(|r| same(r)) {
            reminder.duplicates += existing.duplicates;
        }
        pending.retain(|r| !same(r));
        // 提醒入账即刷新常驻指示三件套（4.1/4.2/4.5）；悬浮胶囊顺带短暂
        // 展开这条提醒的标题再缩回——标题先进栈里留一份，reminder 马上要入清单。
        let flash_title = reminder.title.clone();
        pending.push(reminder);
        let overflow = pending.len().saturating_sub(50);
        let evicted_ids: Vec<String> = if overflow > 0 {
            pending.drain(..overflow).map(|r| r.id).collect()
        } else {
            Vec::new()
        };
        drop(pending);
        for evicted in evicted_ids {
            self.mask_close_if_showing(&evicted);
            lock_or_recover(&self.mask_backed_out).remove(&evicted);
        }
        self.refresh_indicators_flashing(&flash_title);
        // 主界面的待处理列表与概览同步（新提醒入清单，三区工作台）。
        crate::win::main_refresh(self, "reminder");
    }

    pub fn ack_all(&self, reason: &str) {
        self.ack_all_for(reason, UiSource::Card);
    }

    /// 全部确认的按来源版本（三区工作台）：角落卡片侧走旧路（连右下角卡片一起
    /// 收起）；主界面侧不碰角落卡片——确认后只刷新托盘角标与常驻指示，再推
    /// 一条主界面刷新，让列表立即清空。
    pub fn ack_all_for(&self, reason: &str, source: UiSource) {
        let current_id = self
            .current
            .lock_safe()
            .as_ref()
            .map(|r| r.id.clone())
            .unwrap_or_else(|| "-".into());
        let cleared = self.pending.lock_safe().len();
        crate::pipe::log(&format!(
            "ack_all reason={reason} reminder={current_id} cleared_pending={cleared} source={source:?}"
        ));
        if source == UiSource::Card {
            crate::win::hide_card(self);
            // 只有角落侧的确认才撤下正在展示的卡片：主界面侧确认时 current
            // 保持原样——角落卡片要等它自己的到点收起或用户点击，提前清掉
            // current 会让到点收起找不到目标、卡片永远留在屏上。
            *self.current.lock_safe() = None;
        }
        self.pending.lock_safe().clear();
        // 清单清空即收起遮罩（4.7）：待处理都确认了，遮罩没有理由继续盖屏。
        self.mask_close_any();
        // 确认清零即还原默认图标、更新悬停文字，光晕渐隐、胶囊淡出（4.1/4.2/4.5）。
        self.refresh_indicators();
        // 主界面（设置窗口）的列表同步清空；窗口没开或页面没加载完时静默忽略。
        if cleared > 0 {
            crate::win::main_refresh(self, "ack");
        }
    }

    // ---------------- 「知道了」二次确认（本次任务 2） ----------------

    /// 卡片「知道了」与「点击卡片动作 = 确认掉」共用的确认范围（第 1 波）：
    /// all（默认，现状）一次清空全部待处理；current 只撤下正在展示的这一条，
    /// 其余留在待处理列表并顺带切出列表视图接着处理。没有正在展示的卡片时
    /// 按清空全部处理（此时也没有「当前条」可确认）。待处理列表底部的
    /// 「全部确认」按钮仍走 ack_all，不受本项影响。
    pub fn ack_from_card_for_id(&self, id: Option<&str>, reason: &str) {
        let scope = self.settings.lock_safe().ack_scope;
        match scope {
            AckScope::All => self.ack_all(reason),
            AckScope::Current => {
                let target_id = id
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| self.current.lock_safe().as_ref().map(|r| r.id.clone()));
                match target_id {
                    Some(id) => {
                        self.dismiss(&id, reason);
                    }
                    None => self.ack_all(reason),
                }
            }
        }
    }

    /// 处理卡片「知道了」的一次点击（本次任务 2）：开关关着（默认）一次点击
    /// 直接确认，确认范围按「知道了范围」设置（默认清空全部，现状行为）；
    /// 开着时按二次确认窗口判定——窗口内第二次点击才确认，否则进入确认态
    /// 并挂 2 秒到点还原定时（代数作废旧定时，与轻量条滑走同一做法）。
    #[cfg(test)]
    pub fn ack_click(&self) {
        self.ack_click_for_id(None);
    }

    pub fn ack_click_for_id(&self, id: Option<&str>) {
        let enabled = self.settings.lock_safe().ack_double_click;
        let now = Instant::now();
        let armed = self.ack_armed_at.lock_safe().take();
        if ack_click_confirms(enabled, armed, now) {
            self.ack_from_card_for_id(id, "ui:ack_double");
            return;
        }
        if !enabled {
            self.ack_from_card_for_id(id, "ui:ack");
            return;
        }
        // 第一次点击：进入确认态。武装时刻入表、代数 +1，旧还原定时到点发现
        // 代数对不上就自动作废；新定时到点把按钮文字还原成「知道了」。
        *self.ack_armed_at.lock_safe() = Some(now);
        let epoch = {
            let mut epoch = self.ack_arm_epoch.lock_safe();
            *epoch += 1;
            *epoch
        };
        crate::pipe::log("ack_arm reason=ui:ack_first_click");
        crate::win::push_ack_arm(self, true);
        let Some(this) = self.self_ref.get().and_then(|w| w.upgrade()) else {
            return;
        };
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(ACK_CONFIRM_WINDOW).await;
            let cleared = {
                let mut cur_epoch = lock_or_recover(&this.ack_arm_epoch);
                if *cur_epoch == epoch {
                    *lock_or_recover(&this.ack_armed_at) = None;
                    let _ = &mut *cur_epoch;
                    true
                } else {
                    false
                }
            };
            if cleared {
                crate::win::push_ack_arm(&this, false);
            }
        });
    }

    /// 清掉二次确认的武装状态（新卡片上屏、切到列表/历史视图时调用）：
    /// 按钮文字由页面每次展示时重画还原，宿主侧状态与之对齐，确认窗口
    /// 不会从旧卡片串到新卡片上。代数 +1 顺带作废挂着的还原定时。
    pub fn reset_ack_arm(&self) {
        *self.ack_armed_at.lock_safe() = None;
        *self.ack_arm_epoch.lock_safe() += 1;
    }

    /// 撤销单条提醒（自动收起 / 列表行内 ×）：只处理这一条，其他待处理保持不变。
    /// 返回是否确实命中了待处理或当前展示中的条目。
    pub fn dismiss(&self, id: &str, reason: &str) -> bool {
        self.dismiss_for(id, reason, UiSource::Card)
    }

    /// 撤销单条提醒的按来源版本（三区工作台）：角落卡片侧走旧路——正在展示的
    /// 对应卡片收起、旧列表视图刷新为剩余项；主界面侧不碰角落卡片——正在展示
    /// 的卡片原样留着（右下角只负责弹单条新提醒），只刷新托盘角标与常驻指示，
    /// 并推一条主界面刷新让列表立即少一条。
    pub fn dismiss_for(&self, id: &str, reason: &str, source: UiSource) -> bool {
        let mut pending = self.pending.lock_safe();
        let before = pending.len();
        pending.retain(|r| r.id != id);
        let removed = before != pending.len();
        drop(pending);
        // 撤掉一条就顺带收起遮罩（4.7）：遮的正是在撤的这条才动，否则无感。
        self.mask_close_if_showing(id);
        lock_or_recover(&self.mask_backed_out).remove(id);
        if removed {
            crate::pipe::log(&format!(
                "dismiss reason={reason} id={id} source={source:?}"
            ));
            // 撤掉一条也同步刷新常驻指示三件套（4.1/4.2/4.5）。
            self.refresh_indicators();
            crate::win::main_refresh(self, "ack");
        }
        let is_current = lock_or_recover(&self.current)
            .as_ref()
            .map(|r| r.id == id)
            .unwrap_or(false);
        // 只有角落侧的确认才收右下角卡片；自动收起不主动弹出旧列表抢焦点。
        if source == UiSource::Card {
            let list_open = *lock_or_recover(&self.card_view) == CardView::List;
            if is_current {
                *lock_or_recover(&self.card_autohide_epoch) += 1;
                crate::win::hide_card(self);
                *lock_or_recover(&self.current) = None;
                if reason != "auto-hide" || list_open {
                    crate::win::show_pending_list(self);
                }
            } else if removed && list_open {
                crate::win::show_pending_list(self);
            }
        }
        removed || is_current
    }

    // ---------------- 回到对话自动清卡（1.3 第 3 条） ----------------

    /// 清掉某个会话挂着的全部待处理提醒：从待处理清单移除、正在展示的对应
    /// 卡片收起、遮罩按条收起、常驻指示刷新；被清的提醒逐条在运行流水账记
    /// 一笔（历史留底入账时已写过，不动，翻旧账仍完整）。清卡不是确认——
    /// 不触发任何确认动作，只当「用户人已经回来了」处理。「无人回应重呼」
    /// 与「超时遮罩」的到点定时无需显式取消：它们每轮到点都先核对这条还在
    /// 不在清单里，条目被清后自然空转停掉。开关关着时整体不动作。
    pub fn clear_for_session(&self, session_id: &str) {
        self.clear_for_session_for(session_id, UiSource::Card);
    }

    /// 清掉某个会话挂着的全部待处理提醒的按来源版本（三区工作台）：后台轮询
    /// 「回到对话自动清卡」走角落侧老路（正在展示的对应卡片照旧收起）；
    /// 主界面侧发起的清卡不碰角落卡片，只刷新托盘角标、常驻指示与主界面列表。
    pub fn clear_for_session_for(&self, session_id: &str, source: UiSource) {
        let enabled = self.settings.lock_safe().back_to_chat_clear;
        if !enabled {
            return;
        }
        let cleared: Vec<String> = {
            let mut pending = lock_or_recover(&self.pending);
            let ids: Vec<String> = pending
                .iter()
                .filter(|r| r.session_id == session_id)
                .map(|r| r.id.clone())
                .collect();
            pending.retain(|r| r.session_id != session_id);
            ids
        };
        let snoozed_cleared = {
            let mut snoozed = lock_or_recover(&self.snoozed);
            let before = snoozed.len();
            snoozed.retain(|entry| entry.reminder.session_id != session_id);
            before.saturating_sub(snoozed.len())
        };
        if cleared.is_empty() && snoozed_cleared == 0 {
            return;
        }
        if cleared.is_empty() {
            crate::pipe::log(&format!(
                "clear snoozed reason=back_to_chat session={session_id} count={snoozed_cleared}"
            ));
            self.refresh_indicators();
            crate::win::main_refresh(self, "ack");
            return;
        }
        for id in &cleared {
            crate::pipe::log(&format!(
                "clear reason=back_to_chat session={session_id} id={id} source={source:?}"
            ));
            // 遮的正是在清的这条才收起遮罩，否则无感。
            self.mask_close_if_showing(id);
            lock_or_recover(&self.mask_backed_out).remove(id);
        }
        // 正在展示的是这个会话的卡片（含普通通报卡）：只有角落侧的清卡才把它
        // 收起——人已回到对话，角落卡片让路；主界面侧的清卡不碰角落。
        if source == UiSource::Card {
            let list_open = *lock_or_recover(&self.card_view) == CardView::List;
            let current_in_session = self
                .current
                .lock_safe()
                .as_ref()
                .map(|r| r.session_id == session_id)
                .unwrap_or(false);
            if current_in_session {
                let current_id = lock_or_recover(&self.current)
                    .as_ref()
                    .map(|r| r.id.clone());
                if let Some(id) = current_id {
                    self.collapse(&id, "back_to_chat");
                }
            }
            if list_open {
                crate::win::show_pending_list(self);
            }
        }
        // 清单变少即刷新常驻指示三件套（托盘角标/光晕/胶囊）与主界面列表。
        self.refresh_indicators();
        crate::win::main_refresh(self, "ack");
    }

    /// 回到对话自动清卡的轮询循环（1.3 第 3 条）：定期扫一遍会话线索目录，
    /// 某会话的「最后一条指令」时刻比上次见到的更新，说明用户刚在那个对话里
    /// 发出了新指令，清掉它挂着的待处理提醒。信号源与对话标题同一条链路——
    /// CLI 的指令钩子（各家助手的 UserPromptSubmit）落盘的会话线索；没接这条
    /// 链路的助手（DSH、MCP 直连等）没有这个信号，如实不覆盖，卡片照常挂着。
    pub fn spawn_back_to_chat_watcher(state: &Arc<AppState>) {
        let state = state.clone();
        tauri::async_runtime::spawn(async move {
            let mut ticks: u64 = 0;
            loop {
                tokio::time::sleep(BACK_TO_CHAT_POLL).await;
                ticks = ticks.wrapping_add(1);
                let s_clone = state.clone();
                let do_prune = ticks == 1 || ticks.is_multiple_of(1800);
                let _ = tokio::task::spawn_blocking(move || {
                    if do_prune {
                        let _ = session::prune_stale_hints(Duration::from_secs(14 * 24 * 3600));
                    }
                    s_clone.poll_back_to_chat();
                })
                .await;
            }
        });
    }

    /// 轮询的一轮：读会话线索目录，对比各会话的指令时刻；触发的会话在锁外
    /// 逐个清卡。开关关着时清空基线（下次打开重新建立基线，避免误清旧提醒）。
    fn poll_back_to_chat(&self) {
        self.poll_back_to_chat_from(&agentbell_core::paths::sessions_dir());
    }

    fn poll_back_to_chat_from(&self, dir: &std::path::Path) {
        if !lock_or_recover(&self.settings).back_to_chat_clear {
            lock_or_recover(&self.prompt_seen).clear();
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut seen_now: Vec<(String, String)> = Vec::new();
        for entry in entries.flatten() {
            if !entry.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
                continue;
            }
            let Some(hint) = session::read_hint_file(&entry.path()) else {
                continue;
            };
            if hint.session_id.is_empty() || hint.updated_at.is_empty() {
                continue;
            }
            seen_now.push((hint.session_id, hint.updated_at));
        }
        let mut arrived: Vec<String> = Vec::new();
        {
            let mut seen = self.prompt_seen.lock_safe();
            // 已消失的会话条目顺手清掉，表不随历史无限增长。
            seen.retain(|key, _| seen_now.iter().any(|(id, _)| id == key));
            for (session_id, updated_at) in &seen_now {
                let prev = seen.get(session_id).cloned();
                if prompt_arrived(prev.as_deref(), updated_at) {
                    arrived.push(session_id.clone());
                }
                seen.insert(session_id.clone(), updated_at.clone());
            }
        }
        for session_id in arrived {
            self.clear_for_session(&session_id);
        }
    }

    /// 打开待处理列表（三区工作台）：统一落到主界面「列表 · 待处理」页签。
    /// 托盘菜单、悬浮胶囊、全局快捷键、设置页按钮与命令行 list 指令都走这里；
    /// 没有界面句柄（启动极早期）时退回角落旧列表视图，行为不变。
    pub fn open_pending_list(&self) {
        if let Some(app) = self.app.get() {
            crate::win::open_main(app, Some("list"), Some("pending"));
            return;
        }
        crate::win::show_pending_list(self);
    }

    pub fn pending(&self) -> usize {
        self.pending.lock_safe().len()
    }

    /// 未确认提醒的摘要（status / MCP list_pending 用）。
    pub fn pending_summaries(&self) -> Value {
        let pending = self.pending.lock_safe();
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
        *lock_or_recover(&self.card_autohide_epoch) += 1;
        if let Some(reminder) = lock_or_recover(&self.last).clone() {
            *lock_or_recover(&self.current) = Some(reminder.clone());
            // 显式查看用完整卡片：用户点了就是要看全，不按「轻量条」形态展示。
            crate::win::show_reminder_full(self, &reminder);
        }
    }

    /// 待处理列表视图需要的完整数据。
    pub fn pending_items(&self) -> Vec<Reminder> {
        lock_or_recover(&self.pending).clone()
    }

    pub fn snoozed_count(&self) -> usize {
        lock_or_recover(&self.snoozed).len()
    }

    pub fn snoozed_items(&self) -> Vec<(Reminder, String)> {
        lock_or_recover(&self.snoozed)
            .iter()
            .map(|e| (e.reminder.clone(), e.wake_at_iso.clone()))
            .collect()
    }

    pub fn snoozed_summaries(&self) -> Vec<Value> {
        lock_or_recover(&self.snoozed)
            .iter()
            .map(|e| {
                let r = &e.reminder;
                json!({
                    "id": r.id,
                    "agent": r.agent,
                    "agent_name": r.agent_name,
                    "event": r.event,
                    "title": r.title,
                    "project": r.project,
                    "level": r.level,
                    "wake_at": e.wake_at_iso,
                })
            })
            .collect()
    }

    /// 延后提醒：从待处理清单临时移出，按来源决定是否收起角落卡片，到点后重新提醒（不重复写入历史留底）。
    pub fn snooze_reminder(&self, target_id: Option<&str>, minutes: u64) -> Option<(String, u64)> {
        self.snooze_reminder_for(target_id, minutes, UiSource::Card)
            .map(|(id, m, _)| (id, m))
    }

    pub fn snooze_reminder_for(
        &self,
        target_id: Option<&str>,
        minutes: u64,
        source: UiSource,
    ) -> Option<(String, u64, String)> {
        let mins = minutes.clamp(1, 1440);
        let desired = target_id.map(str::trim).filter(|s| !s.is_empty());
        let picked = {
            let mut pending = lock_or_recover(&self.pending);
            let idx = match desired {
                Some(id) => pending.iter().position(|r| r.id == id),
                None => {
                    let cur_id = lock_or_recover(&self.current)
                        .as_ref()
                        .map(|r| r.id.clone());
                    cur_id
                        .as_deref()
                        .and_then(|cid| pending.iter().position(|r| r.id == cid))
                        .or_else(|| pending.len().checked_sub(1))
                }
            };
            idx.map(|i| pending.remove(i)).or_else(|| {
                let current = lock_or_recover(&self.current).clone()?;
                match desired {
                    Some(id) if current.id == id => Some(current),
                    None => Some(current),
                    Some(_) => None,
                }
            })?
        };
        let snoozed_id = picked.id.clone();
        let token = {
            let mut seq = lock_or_recover(&self.snooze_seq);
            *seq = seq.wrapping_add(1);
            *seq
        };
        const MAX_SNOOZED: usize = 50;
        let wake_at_iso = (chrono::Local::now() + chrono::Duration::minutes(mins as i64))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
        {
            let mut snoozed = lock_or_recover(&self.snoozed);
            snoozed.retain(|e| e.reminder.id != snoozed_id);
            snoozed.push(SnoozedEntry {
                reminder: picked,
                token,
                wake_at_iso: wake_at_iso.clone(),
            });
            let overflow = snoozed.len().saturating_sub(MAX_SNOOZED);
            if overflow > 0 {
                snoozed.drain(..overflow);
            }
        }
        crate::pipe::log(&format!(
            "snooze id={snoozed_id} mins={mins} token={token} wake_at={wake_at_iso}"
        ));
        self.mask_close_if_showing(&snoozed_id);
        lock_or_recover(&self.mask_backed_out).remove(&snoozed_id);
        if source == UiSource::Card {
            let is_current = lock_or_recover(&self.current)
                .as_ref()
                .is_some_and(|r| r.id == snoozed_id);
            if is_current {
                self.collapse(&snoozed_id, "snooze");
            }
        }
        self.refresh_indicators();
        crate::win::main_refresh(self, "ack");

        if let Some(state) = self.self_ref.get().and_then(|w| w.upgrade()) {
            let wait = Duration::from_secs(mins * 60);
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(wait).await;
                state.wake_snoozed(token);
            });
        }
        Some((snoozed_id, mins, wake_at_iso))
    }

    fn rearm_important_timers(&self, reminder: &Reminder) {
        if reminder.level < 2 {
            return;
        }
        let (realert, mask_enabled) = {
            let s = lock_or_recover(&self.settings);
            (s.realert, s.mask_enabled)
        };
        if realert {
            self.spawn_realert(reminder);
        }
        if mask_enabled {
            self.spawn_mask_timer(reminder);
        }
    }

    /// 唤醒到点的暂缓提醒：放回待处理清单、重弹卡片并播报（不重复写入历史留底）。
    pub fn wake_snoozed(&self, token: u64) -> bool {
        let entry = {
            let mut snoozed = lock_or_recover(&self.snoozed);
            let Some(pos) = snoozed.iter().position(|e| e.token == token) else {
                return false;
            };
            snoozed.remove(pos)
        };
        let reminder = entry.reminder;
        crate::pipe::log(&format!("snooze wake id={} token={token}", reminder.id));
        let hide_card = self.in_dnd_window() && self.settings.lock_safe().dnd_hide_cards;
        self.push_pending(reminder.clone());
        *lock_or_recover(&self.last) = Some(reminder.clone());
        *lock_or_recover(&self.card_autohide_epoch) += 1;
        let speech = self.build_speech(&reminder);
        self.play_alert(&reminder.agent, reminder.level, speech);
        if !hide_card {
            *lock_or_recover(&self.current) = Some(reminder.clone());
            crate::win::show_reminder_full(self, &reminder);
            self.rearm_important_timers(&reminder);
        }
        true
    }

    /// 手动唤醒指定 ID 或全部已延后提醒（不重复写入历史留底）。
    pub fn wake_snoozed_by_id(&self, target_id: Option<&str>, source: UiSource) -> Vec<String> {
        let desired = target_id.map(str::trim).filter(|s| !s.is_empty());
        let entries: Vec<SnoozedEntry> = {
            let mut snoozed = lock_or_recover(&self.snoozed);
            match desired {
                Some(id) => snoozed
                    .iter()
                    .position(|e| e.reminder.id == id)
                    .map(|idx| vec![snoozed.remove(idx)])
                    .unwrap_or_default(),
                None => std::mem::take(&mut *snoozed),
            }
        };
        if entries.is_empty() {
            return Vec::new();
        }
        let hide_card = self.in_dnd_window() && self.settings.lock_safe().dnd_hide_cards;
        let mut woken_ids = Vec::with_capacity(entries.len());
        let mut last_reminder: Option<Reminder> = None;
        for entry in entries {
            let reminder = entry.reminder;
            crate::pipe::log(&format!("snooze wake_manual id={}", reminder.id));
            woken_ids.push(reminder.id.clone());
            self.push_pending(reminder.clone());
            if !hide_card {
                self.rearm_important_timers(&reminder);
            }
            last_reminder = Some(reminder);
        }
        if source == UiSource::Card {
            if let Some(last) = last_reminder {
                *lock_or_recover(&self.last) = Some(last.clone());
                *lock_or_recover(&self.card_autohide_epoch) += 1;
                let speech = self.build_speech(&last);
                self.play_alert(&last.agent, last.level, speech);
                if !hide_card {
                    *lock_or_recover(&self.current) = Some(last.clone());
                    crate::win::show_reminder_full(self, &last);
                }
            }
        } else {
            self.refresh_indicators();
            crate::win::main_refresh(self, "new");
        }
        woken_ids
    }

    /// 当前生效语言（第 2 波多语言）：按设置的界面语言档解析——固定档直接
    /// 返回，「跟随系统」档用进程内缓存的系统显示语言（`crate::lang`），
    /// 不重复探测。托盘、通知、报错、导出与窗口推送统一从这一处取语言。
    pub fn effective_language(&self) -> agentbell_core::i18n::Lang {
        self.settings
            .lock_safe()
            .ui_language
            .resolve(crate::lang::system_lang())
    }

    pub fn current_summary(&self) -> Value {
        self.current
            .lock_safe()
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
        // 测试提醒全文（标题 / 说明 / 语音）按当前生效语言出（第 2 波三语）；
        // 简中档与改动前逐字一致。
        use agentbell_core::i18n::{t, Key};
        let lang = self.effective_language();
        let reminder = Reminder {
            id: uuid::Uuid::new_v4().to_string(),
            agent: "agentbell".into(),
            agent_name: "AgentBell".into(),
            event: "notify".into(),
            event_label: t(Key::EventNotify, lang).to_string(),
            level: 1,
            title: t(Key::TestTitle, lang).to_string(),
            project: t(Key::PlaceholderLocal, lang).to_string(),
            session_id: "test".into(),
            session_short: "test".into(),
            cwd: String::new(),
            handoff: String::new(),
            message: t(Key::TestMessage, lang).to_string(),
            occurred_at: util::now_iso(),
            duplicates: 1,
            transient: false,
            tool_confirm: None,
            privacy_masked: None,
        };
        *self.current.lock_safe() = Some(reminder.clone());
        *self.last.lock_safe() = Some(reminder.clone());
        crate::win::show_reminder(self, &reminder);
        self.play_alert("agentbell", 1, t(Key::TestSpeech, lang).to_string());
    }
}

pub fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(|v| v.as_str())
}

fn bool_field(value: &Value, key: &str) -> bool {
    match value.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s.trim().eq_ignore_ascii_case("true"),
        _ => false,
    }
}

/// 托盘角标的着色档：琥珀=待确认、红=出错、灰=静音（含一键暂停）。
/// 判定统一走 indicators::resident_tier（4.2/4.5 与角标共用同一份口径），
/// 这里只保留「画到托盘图标上」所需的档位与颜色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayBadge {
    Muted,
    Error,
    NeedsInput,
}

impl TrayBadge {
    /// 角标圆点的颜色（琥珀 / 红 / 灰），与常驻档配色同源。
    fn color(self) -> [u8; 3] {
        self.resident_tier().color()
    }

    /// 对应的常驻档（颜色由此而来）。
    fn resident_tier(self) -> crate::indicators::ResidentTier {
        match self {
            Self::NeedsInput => crate::indicators::ResidentTier::NeedsInput,
            Self::Error => crate::indicators::ResidentTier::Error,
            Self::Muted => crate::indicators::ResidentTier::Muted,
        }
    }
}

/// 角标数字的点阵字形：每个数字 5 行、每行 3 位（1 为实心），最高位在最左。
const BADGE_DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111], // 0
    [0b010, 0b110, 0b010, 0b010, 0b111], // 1
    [0b111, 0b001, 0b111, 0b100, 0b111], // 2
    [0b111, 0b001, 0b111, 0b001, 0b111], // 3
    [0b101, 0b101, 0b111, 0b001, 0b001], // 4
    [0b111, 0b100, 0b111, 0b001, 0b111], // 5
    [0b111, 0b100, 0b111, 0b101, 0b111], // 6
    [0b111, 0b001, 0b001, 0b001, 0b001], // 7
    [0b111, 0b101, 0b111, 0b101, 0b111], // 8
    [0b111, 0b101, 0b111, 0b001, 0b111], // 9
];

/// 把待处理数量拆成点阵数字序列；超过 99 条按 99 显示。
fn badge_digits(count: usize) -> Vec<usize> {
    let shown = count.min(99);
    if shown < 10 {
        vec![shown]
    } else {
        vec![shown / 10, shown % 10]
    }
}

/// 在默认托盘图标副本上叠加角标：右下角一枚实色圆点加白色描边，圆心画待处理数量
/// （单位数放得下就放大一倍，保证能看清）。返回新的像素数据
/// （每像素 4 字节 RGBA，逐行自上而下排列）。
fn draw_tray_badge(
    base_rgba: &[u8],
    width: u32,
    height: u32,
    badge: TrayBadge,
    count: usize,
) -> Vec<u8> {
    let mut px = base_rgba.to_vec();
    let digits = badge_digits(count);
    // 圆点半径约取图标边长的四分之一（最小 6），贴右下角、留 2 像素边距。
    let r = (width.min(height) / 4).max(6) as f64;
    let cx = width as f64 - 2.0 - r;
    let cy = height as f64 - 2.0 - r;
    let scale = if digits.len() == 1 && (3.0f64).hypot(5.0) <= r - 1.0 {
        2
    } else {
        1
    };
    // 数字点阵（每字宽 3 格 + 间隔 1 格，末字不留间隔）在圆心居中。
    let glyph_w = (digits.len() * 4 - 1) as f64 * scale as f64;
    let glyph_h = 5.0 * scale as f64;
    let gx = cx - glyph_w / 2.0;
    let gy = cy - glyph_h / 2.0;
    let [cr, cg, cb] = badge.color();
    for y in 0..height {
        for x in 0..width {
            let dx = x as f64 + 0.5 - cx;
            let dy = y as f64 + 0.5 - cy;
            let d2 = dx * dx + dy * dy;
            if d2 > r * r {
                continue; // 圆外：保持原图标像素。
            }
            let offset = (y as usize * width as usize + x as usize) * 4;
            let (pr, pg, pb) = if d2 <= (r - 1.0) * (r - 1.0) {
                // 圆心区域：数字笔画画白，其余是角标底色。
                if glyph_contains(x as f64 - gx, y as f64 - gy, &digits, scale) {
                    (255, 255, 255)
                } else {
                    (cr, cg, cb)
                }
            } else {
                (255, 255, 255) // 白色描边，深浅任务栏上都看得清。
            };
            px[offset] = pr;
            px[offset + 1] = pg;
            px[offset + 2] = pb;
            px[offset + 3] = 255;
        }
    }
    px
}

/// 局部坐标（相对数字点阵左上角）是否落在某个数字的实心格上。
fn glyph_contains(gx: f64, gy: f64, digits: &[usize], scale: i32) -> bool {
    let s = scale as f64;
    if gy < 0.0 || gy >= 5.0 * s {
        return false;
    }
    let mut offset = 0.0;
    for &digit in digits {
        let start = offset;
        offset = start + 4.0 * s; // 数字宽 3 格 + 间隔 1 格
        if gx >= start && gx < start + 3.0 * s {
            let row = (gy / s) as usize;
            let col = ((gx - start) / s) as usize;
            return BADGE_DIGITS[digit][row] & (1 << (2 - col)) != 0;
        }
    }
    false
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

/// 时段窗口还剩多少分钟到结束（纯逻辑，主界面运行状态用）：当前时刻在窗口
/// 内时返回剩余分钟数，跨零点窗口按绕回算（22:00–07:00 的 23:30 还剩 450
/// 分钟）。窗口为空（起止相同）或当前不在窗口内返回 None。
fn window_remaining_mins(now_min: u32, start_min: u32, end_min: u32) -> Option<u32> {
    if !minute_in_window(now_min, start_min, end_min) {
        return None;
    }
    let left = if start_min < end_min {
        end_min - now_min
    } else if now_min >= start_min {
        end_min + 1440 - now_min
    } else {
        end_min - now_min
    };
    Some(left)
}

/// 语音念详情用的截断：直接取前 `max_chars` 个字，不加省略号（朗读时不念符号）。
fn speech_excerpt(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

/// 英文播报的按词截断（第 4 波）：超长时截到最后一个完整单词为止，不把单词
/// 拦腰截成两半（半个单词念出来是乱码）；整段没有任何空格可退（超长的单个
/// 长词）时按字符硬截。同样不加省略号（朗读时不念符号）。
fn speech_word_excerpt(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let cut: String = text.chars().take(max_chars).collect();
    match cut.rfind(' ') {
        Some(at) => cut[..at].trim_end().to_string(),
        None => cut,
    }
}

/// 语音里的项目名是否值得念出来（voice-speech-format「含项目名」档；第 4 波
/// 扩成三语）：空串（空目录状态）、简中「本机 / 未命名项目」（配额告警这类
/// 没有工作目录的提醒自报的占位）、繁中「本機 / 未命名專案」（多语言版本的
/// 留底写法）、英文「This device / Unnamed project」（程序自报的英文占位）
/// 与「已隐藏 / 已隱藏 / Hidden」（防窥占位）都不是真实的项目信息，自动省略，
/// 避免念出多余的废话；任务书点名的英文变体 Local / Untitled Project 按
/// 大小写不敏感一并识别。正常项目名原样返回。
fn speech_project_name(project: &str) -> Option<&str> {
    const PLACEHOLDERS: [&str; 13] = [
        "本机",
        "未命名项目", // 简中留底占位词（现状）
        "本機",
        "未命名專案", // 繁中留底写法
        "This device",
        "Unnamed project", // 程序自报的英文占位
        "この PC",
        "無題プロジェクト", // 日语占位
        "Este equipo",
        "Proyecto sin nombre", // 西班牙语占位
        "已隐藏",
        "已隱藏",
        "Hidden", // 防窥占位（第 3 波起可能以多语形态出现）
    ];
    let trimmed = project.trim();
    let meaningless = trimmed.is_empty()
        || PLACEHOLDERS.contains(&trimmed)
        || PLACEHOLDERS
            .iter()
            .any(|p| p.is_char_boundary(0) && trimmed.eq_ignore_ascii_case(p))
        || trimmed.eq_ignore_ascii_case("Local")
        || trimmed.eq_ignore_ascii_case("Untitled Project");
    if meaningless {
        None
    } else {
        Some(trimmed)
    }
}

/// 离席语音抑制纯逻辑（1.3-2）：开关开启且键鼠空闲时长小于阈值（最近几分钟内
/// 有键鼠活动、人在场）才抑制语音；空闲达到阈值（视为离席）或空闲时长探不准
/// （`idle_secs` 为 None）都照常念——宁可不静音也不误静音。
fn voice_suppressed_by_presence(enabled: bool, idle_mins: u32, idle_secs: Option<u64>) -> bool {
    if !enabled {
        return false;
    }
    match idle_secs {
        Some(idle) => idle < u64::from(idle_mins) * 60,
        None => false,
    }
}

/// 全屏聚焦遮罩的到点纯逻辑判定（4.7），升级链里「（可选）超时遮罩」这一步的
/// 触发条件，五个条件缺一不可：
/// - 开关仍开着（挂定时期间被关掉就不遮）；
/// - 级别 ≥2（待确认/出错），普通提醒永远不遮屏；
/// - 提醒仍未确认（还在待处理清单里）；
/// - 用户没有点遮罩空白退回过这一条（退回后不再自动重试）；
/// - 距武装时刻已到设定的分钟档（没到时不遮）。
fn mask_upgrade_due(
    enabled: bool,
    level: u8,
    still_pending: bool,
    backed_out: bool,
    armed_at: Instant,
    timeout: Duration,
) -> bool {
    enabled && level >= 2 && still_pending && !backed_out && armed_at.elapsed() >= timeout
}

/// 同类提醒冷却窗口（1.3 第 9 条）的纯逻辑换算：返回（合并窗口, 条目保留时长）。
/// - 关（默认）：合并窗口 5 秒、条目保留 10 秒，与原有连发去重完全一致；
/// - 1 分钟 / 5 分钟档：整个冷却期内同类事件都并入已有那条，条目保留到
///   冷却结束再稍候片刻，便于老化清理（保留略长于窗口无副作用，只是晚一点删）。
fn cooldown_windows(cooldown: RepeatCooldown) -> (Duration, Duration) {
    match cooldown {
        RepeatCooldown::Off => (Duration::from_secs(5), Duration::from_secs(10)),
        RepeatCooldown::OneMinute => (Duration::from_secs(60), Duration::from_secs(65)),
        RepeatCooldown::FiveMinutes => {
            (Duration::from_secs(5 * 60), Duration::from_secs(5 * 60 + 5))
        }
    }
}

/// 重要例外（本次任务 1/2）的纯逻辑判定：例外开关开着、且这条提醒是重要级别
/// （待确认/出错，级别 ≥2）才放行；轻级别（已完成/普通通报）照旧被压住。
/// 同一份判定用在免打扰/夜间轻声时段与全屏感知两处，行为口径保持一致。
pub fn important_bypass_passes(bypass: bool, level: u8) -> bool {
    bypass && level >= 2
}

/// 重要卡挂着时后到提醒的处理（第 1 波）纯逻辑拆解，按设置档返回
/// （照常出声, 新提醒顶上屏）两个开关：
/// - keep_silent（默认，现状）：原卡保留、静音压住——两个开关都关；
/// - keep_sound：原卡保留、提示音与语音照常放；
/// - replace：新提醒直接顶上屏（原重要提醒留在待处理清单）。
fn suppressed_alert_handling(behavior: SuppressedAlertBehavior) -> (bool, bool) {
    match behavior {
        SuppressedAlertBehavior::KeepSilent => (false, false),
        SuppressedAlertBehavior::KeepSound => (true, false),
        SuppressedAlertBehavior::Replace => (false, true),
    }
}

/// 「知道了」二次确认的点击判定纯逻辑（本次任务 2）：确认开关开着、且距上次
/// 武装未满 2 秒窗口时，这次点击算确认生效；否则算第一次点击（进入确认态）。
/// 窗口判定不依赖到点定时是否已经跑过——定时还原的只是按钮文字，生不生效
/// 以时间窗口为准，两边不会打架。开关关着（默认）不走这里生效：命令端直接
/// 确认清卡，保持现状一键清卡。
fn ack_click_confirms(enabled: bool, armed_at: Option<Instant>, now: Instant) -> bool {
    enabled
        && armed_at
            .map(|at| now.duration_since(at) < ACK_CONFIRM_WINDOW)
            .unwrap_or(false)
}

/// 连响报警的触发判定纯逻辑（本次任务 4）：同一提醒的重复计数恰好达到阈值档
/// 时各报一次（此前之后都不再报，一次循环里报警只响一声）。阈值探不准
/// （0 或旁路送来的非法值）时按「永不触发」处理——保存时会回落到默认 5，
/// 这里只做不误报的保底。
fn rapid_repeat_hits(count: u32, threshold: u32) -> bool {
    threshold >= 1 && count == threshold
}

/// 无人回应重呼节奏档的纯逻辑换算（本次任务 3）：返回（首呼延时，每轮时长，
/// 轮数）。标准档就是原有写死的 30 秒/2 分钟/3 轮；每轮时长都长于首呼延时，
/// 循环里的「本轮余下时间」睡眠不会为负。
fn realert_pace_params(pace: RealertPace) -> (Duration, Duration, u32) {
    match pace {
        // 温和：60 秒首呼，3 分钟升级，共 2 轮。
        RealertPace::Gentle => (Duration::from_secs(60), Duration::from_secs(3 * 60), 2),
        // 标准（默认）：30 秒首呼，2 分钟升级，共 3 轮（约 6 分钟停止）。
        RealertPace::Standard => (Duration::from_secs(30), Duration::from_secs(2 * 60), 3),
        // 执着：30 秒首呼，90 秒升级，共 5 轮（约 7 分半停止）。
        RealertPace::Persistent => (Duration::from_secs(30), Duration::from_secs(90), 5),
    }
}

/// 系统默认提示音的音色档换算（第 5 波 system-beep-tone 的纯逻辑）：按轻重
/// 区分（默认）原样放行；全部柔和统一压成最轻的星号音（级别 1）；全部清脆
/// 统一换成感叹号音（级别 2）。换算发生在任务下发前：系统音的轻重由级别
/// 决定，换级别即换音色；重呼升级写死的级别 3 同样按档换算。轻声/会议的
/// 强制轻音在调用侧先行短路，优先于音色档。
fn tone_adjusted_level(level: u8, tone: BeepTone) -> u8 {
    match tone {
        BeepTone::ByLevel => level,
        BeepTone::AllSoft => 1,
        BeepTone::AllCrisp => 2,
    }
}

/// 重呼的某一时刻该不该补念语音（第 5 波 realert-repeat-voice 的纯逻辑）：
/// 「仅重放提示音」从不念（默认，与现状一致）；「升级提醒时再念一遍」只在
/// 换成重警报音的升级时刻念；「每次重呼都再念一遍」两个时刻都念。
fn realert_round_speaks(mode: RealertVoice, heavy: bool) -> bool {
    match mode {
        RealertVoice::SoundOnly => false,
        RealertVoice::OnEscalation => heavy,
        RealertVoice::EveryRound => true,
    }
}

/// 会议模式时长档（本次任务 5 + 三区工作台）的纯逻辑校验：只认
/// 30/60/120 分钟（第三档统一为 2 小时），旁路送来的界外值回到默认
/// 1 小时（现状行为）。
fn clamp_meeting_mins(mins: u64) -> u64 {
    match mins {
        30 | 60 | 120 => mins,
        _ => MEETING_MODE_DEFAULT_MINS,
    }
}

/// 细横条停留秒数 → 滑走等待时长（形态细节 1 的纯逻辑换算）。秒数来自设置，
/// 保存时已钳制在 3/5/8 档，这里只做机械换算，测试覆盖三档与默认值。
fn bar_linger_duration(secs: u32) -> Duration {
    Duration::from_secs(u64::from(secs))
}

/// 这一轮任务跑了多久（1.3 第 1 条忙碌阈值的时长计算）：从「开始信号」
/// （CLI 的指令钩子在用户发新指令时落盘的会话线索时间，即会话线索里的
/// updated_at）到本条提醒的发生时间，返回相隔的秒数。任一时间解析不了、
/// 或相隔为负（提醒早于最后一次开始信号，属旧一轮的旧事，开始信号对不上号）
/// 都返回 None，由判定端按「探不准」处理。
fn turn_elapsed_secs(start_iso: &str, occurred_iso: &str) -> Option<i64> {
    let start = chrono::DateTime::parse_from_rfc3339(start_iso).ok()?;
    let occurred = chrono::DateTime::parse_from_rfc3339(occurred_iso).ok()?;
    let secs = occurred.signed_duration_since(start).num_seconds();
    (secs >= 0).then_some(secs)
}

/// 忙碌阈值判定（1.3 第 1 条）纯逻辑：开关开着、且是轻级别提醒（已完成/普通
/// 通报，级别 1）、且本会话有可算的任务时长、且时长不足阈值，四条齐备才跳过。
/// 相隔恰好达到阈值（含整秒相等）算长任务，照常提醒；重要提醒（级别 ≥2）
/// 永远不跳；没有开始信号（None）照常提醒——宁可多提醒也不误吞。
fn small_task_skipped(
    enabled: bool,
    threshold_secs: u32,
    level: u8,
    elapsed_secs: Option<i64>,
) -> bool {
    enabled && level == 1 && matches!(elapsed_secs, Some(secs) if secs < i64::from(threshold_secs))
}

/// 「用户回到对话」判定（1.3 第 3 条）纯逻辑：上次见过的会话线索时间存在、
/// 且本次的更新（两边都能解析成时间且严格更大），才算用户刚在这个会话里
/// 发出了新指令。上次为 None 只当首次见到的基线，不触发——程序启动或刚打开
/// 开关的第一轮扫描不该把盘里所有旧会话都当成「刚回到对话」；任一时间解析
/// 不了不动作，探不准宁可不清卡。
fn prompt_arrived(prev: Option<&str>, current: &str) -> bool {
    let Some(prev) = prev else {
        return false;
    };
    let (Ok(prev_at), Ok(cur_at)) = (
        chrono::DateTime::parse_from_rfc3339(prev),
        chrono::DateTime::parse_from_rfc3339(current),
    ) else {
        return false;
    };
    cur_at > prev_at
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;
    use crate::settings::{CardClickAction, SoundVoiceGap};
    use serde_json::json;

    fn state() -> (Arc<AppState>, mpsc::Receiver<AudioJob>) {
        let (tx, rx) = mpsc::channel();
        let state = AppState::new(tx);
        *state.settings.lock().unwrap() = Settings::default();
        *state.mute_until.lock().unwrap() = None;
        redirect_history_to_temp(&state);
        (state, rx)
    }

    /// 把历史留底指到测试专用的临时文件：测试里的提醒不混进真实历史。
    fn redirect_history_to_temp(state: &AppState) {
        let dir =
            std::env::temp_dir().join(format!("agentbell-state-history-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        *state.history_file.lock().unwrap() = dir.join("reminders.jsonl");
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
                file: None,
                volume: None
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
        // 语言档显式锁简中：断言与改动前逐字一致，不随测试机的系统语言漂移。
        st.settings.lock().unwrap().ui_language = crate::settings::UiLanguage::ZhCn;

        st.emit_test();

        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound {
                level: 1,
                file: None,
                volume: None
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

    /// 测试提醒全文三语（第 2 波）：卡片标题/说明与语音按设置的语言档出；
    /// 简中与改动前逐字一致，英文档出英文句子。
    #[test]
    fn test_reminder_speaks_in_current_language() {
        use crate::settings::UiLanguage;
        let (st, audio_rx) = state();
        st.settings.lock().unwrap().ui_language = UiLanguage::En;
        st.emit_test();
        let current = st.current_summary();
        assert_eq!(current["title"], json!("Test reminder: pipeline OK"));
        // 第一条是提示音，第二条才是语音。
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound {
                level: 1,
                file: None,
                volume: None
            }
        ));
        let AudioJob::Speak { text, .. } = audio_rx.try_recv().unwrap() else {
            panic!("第二条应是语音");
        };
        assert_eq!(text, "AgentBell test reminder, pipeline working");
        // 卡片说明也是英文（current_summary 不带 message，直接看 last）。
        assert!(st
            .last
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .message
            .contains("reminder pipeline is working"),);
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
        // 语言档显式锁简中：断言与改动前逐字一致，不随测试机的系统语言漂移。
        st.settings.lock().unwrap().ui_language = crate::settings::UiLanguage::ZhCn;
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
        assert!(
            text.starts_with("WorkBuddy 需要你确认，对话《详情验收》"),
            "{text}"
        );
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
            ui_language: crate::settings::UiLanguage::ZhCn,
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
        st.settings.lock().unwrap().ui_language = crate::settings::UiLanguage::ZhCn;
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
        assert_eq!(
            file.as_deref(),
            Some(global.as_path()),
            "没配的档退回全局音"
        );

        // 清理临时文件。
        let _ = std::fs::remove_dir_all(tier.parent().unwrap());
        let _ = std::fs::remove_dir_all(global.parent().unwrap());
    }

    // ---------------- 提示音音量（2.4） ----------------

    #[test]
    fn sound_volume_only_rides_with_custom_file() {
        let (st, audio_rx) = state();
        let wav = temp_wav("vol", b"RIFF\x24\x00\x00\x00WAVEfmt ");
        let mut settings = Settings::default();
        settings.sound_file = Some(wav.to_string_lossy().into_owned());
        settings.sound_volume_mode = crate::settings::SoundVolumeMode::Fixed;
        settings.sound_volume = 45;
        *st.settings.lock().unwrap() = settings;

        // 自定义音 + 固定音量：任务带上 45% 的音量。
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "s-vol", "title_hint": "音量验收"
            }),
            EventOrigin::Live,
        );
        let AudioJob::Sound { file, volume, .. } = audio_rx.try_recv().unwrap() else {
            panic!("应有提示音任务");
        };
        assert_eq!(file.as_deref(), Some(wav.as_path()));
        assert_eq!(volume, Some(45), "固定音量应随自定义音频下发");
        let _ = audio_rx.try_recv().unwrap(); // 随后的语音任务，与本条无关

        // 换回跟随 Windows：任务不再带音量，播放端不做额外衰减。
        st.settings.lock().unwrap().sound_volume_mode =
            crate::settings::SoundVolumeMode::FollowSystem;
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "s-vol2", "title_hint": "音量验收二"
            }),
            EventOrigin::Live,
        );
        let AudioJob::Sound { volume, .. } = audio_rx.try_recv().unwrap() else {
            panic!("应有提示音任务");
        };
        assert_eq!(volume, None);
        let _ = audio_rx.try_recv().unwrap(); // 随后的语音任务，与本条无关

        // 没有自定义音（系统默认）时固定档也不带音量：系统默认音没有音量旋钮。
        st.settings.lock().unwrap().sound_volume_mode = crate::settings::SoundVolumeMode::Fixed;
        st.settings.lock().unwrap().sound_file = None;
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "s-vol3", "title_hint": "音量验收三"
            }),
            EventOrigin::Live,
        );
        let AudioJob::Sound { file, volume, .. } = audio_rx.try_recv().unwrap() else {
            panic!("应有提示音任务");
        };
        assert_eq!(file, None);
        assert_eq!(volume, None, "系统默认音不下发音量");
        let _ = std::fs::remove_dir_all(wav.parent().unwrap());
    }

    // ---------------- 按助手区分声音（3.4） ----------------

    #[test]
    fn agent_sound_beats_tier_then_falls_back() {
        let (st, audio_rx) = state();
        let zcode_wav = temp_wav("zcode-s", b"RIFF\x30\x00\x00\x00WAVEfmt ");
        let tier = temp_wav("atier-s", b"RIFF\x28\x00\x00\x00WAVEfmt ");
        let global = temp_wav("aglobal-s", b"RIFF\x20\x00\x00\x00WAVEfmt ");
        let mut settings = Settings::default();
        settings.sound_file = Some(global.to_string_lossy().into_owned());
        settings.sound_file_error = Some(tier.to_string_lossy().into_owned());
        settings
            .agent_sound_files
            .insert("workbuddy".into(), zcode_wav.to_string_lossy().into_owned());
        settings.sound_volume_mode = crate::settings::SoundVolumeMode::Fixed;
        settings.sound_volume = 45;
        settings.notify_errors = true;
        *st.settings.lock().unwrap() = settings;

        // ZCode 没配专属音：出错档有自己的配置，用出错档。
        st.handle_event(
            json!({
                "kind": "event", "agent": "zcode", "event": "error",
                "session_id": "s-agent-z", "title_hint": "取音验收出错"
            }),
            EventOrigin::Live,
        );
        let AudioJob::Sound { file, .. } = audio_rx.try_recv().unwrap() else {
            panic!("应有提示音任务");
        };
        assert_eq!(
            file.as_deref(),
            Some(tier.as_path()),
            "没配专属音的助手用事件档位音"
        );
        let _ = audio_rx.try_recv().unwrap(); // 随后的语音任务，与本条无关
        st.ack_all("test:clear-agent-z");

        // WorkBuddy 出错：专属音优先于事件档位音，且作为自定义音频带上下发的音量。
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "error",
                "session_id": "s-agent-w", "title_hint": "取音验收出错二"
            }),
            EventOrigin::Live,
        );
        let AudioJob::Sound { file, volume, .. } = audio_rx.try_recv().unwrap() else {
            panic!("应有提示音任务");
        };
        assert_eq!(
            file.as_deref(),
            Some(zcode_wav.as_path()),
            "专属音优先于事件档位音"
        );
        assert_eq!(volume, Some(45), "助手专属音属自定义音频，同样带音量");
        let _ = audio_rx.try_recv().unwrap(); // 随后的语音任务，与本条无关
        st.ack_all("test:clear-agent-w");

        // WorkBuddy 待确认：专属音不分事件档，照样优先。
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-agent-w2", "title_hint": "取音验收待确认"
            }),
            EventOrigin::Live,
        );
        let AudioJob::Sound { file, .. } = audio_rx.try_recv().unwrap() else {
            panic!("应有提示音任务");
        };
        assert_eq!(file.as_deref(), Some(zcode_wav.as_path()));
        let _ = audio_rx.try_recv().unwrap(); // 随后的语音任务，与本条无关

        // Codex 待确认：没配专属音、待确认档也没配，退回全局音。
        st.ack_all("test:clear-agent-w2");
        st.handle_event(
            json!({
                "kind": "event", "agent": "codex", "event": "needs_input",
                "session_id": "s-agent-c", "title_hint": "取音验收待确认二"
            }),
            EventOrigin::Live,
        );
        let AudioJob::Sound { file, .. } = audio_rx.try_recv().unwrap() else {
            panic!("应有提示音任务");
        };
        assert_eq!(
            file.as_deref(),
            Some(global.as_path()),
            "层层没配的退回全局音"
        );

        for dir in [zcode_wav, tier, global] {
            let _ = std::fs::remove_dir_all(dir.parent().unwrap());
        }
    }

    #[test]
    fn agent_sound_missing_file_falls_down_the_chain() {
        let (st, _audio_rx) = state();
        let tier = temp_wav("atier-m", b"RIFF\x28\x00\x00\x00WAVEfmt ");
        let mut settings = Settings::default();
        settings.agent_sound_files.insert(
            "workbuddy".into(),
            r"E:\no-such-dir\agentbell-gone.wav".into(),
        );
        settings.sound_file_needs_input = Some(tier.to_string_lossy().into_owned());
        *st.settings.lock().unwrap() = settings;

        // 专属音的副本被删掉：当成没配过，落回事件档位音。
        let AudioJob::Sound { file, volume, .. } = st.alert_sound_job("workbuddy", 2, false) else {
            panic!("应有提示音任务");
        };
        assert_eq!(file.as_deref(), Some(tier.as_path()));
        assert_eq!(volume, None, "音量只随实际用的自定义音频下发");
        let _ = std::fs::remove_dir_all(tier.parent().unwrap());
    }

    // ---------------- 按助手关闭提醒（2.7） ----------------

    #[test]
    fn muted_agent_suppresses_everything_at_intake() {
        let (st, audio_rx) = state();
        st.settings
            .lock()
            .unwrap()
            .muted_agents
            .push("workbuddy".into());

        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-mute-w", "title_hint": "静音助手验收"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["suppressed"], json!(true));
        assert_eq!(response["reason"], json!("agent_muted"));
        assert!(st.current_summary().is_null(), "关掉的助手不弹卡");
        assert_eq!(st.pending(), 0, "关掉的助手不计数");
        assert!(
            matches!(audio_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "关掉的助手不出声不念话"
        );
        assert_eq!(st.history_entries().len(), 0, "未入账也就不留底");

        // 没关掉的助手照常提醒。
        st.handle_event(
            json!({
                "kind": "event", "agent": "zcode", "event": "needs_input",
                "session_id": "s-mute-z", "title_hint": "静音助手验收对照"
            }),
            EventOrigin::Live,
        );
        assert_eq!(st.pending(), 1);
        assert_eq!(st.history_entries().len(), 1);
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound { level: 2, .. }
        ));

        // 把助手重新打开后提醒恢复（开关即时生效）。
        st.ack_all("test:clear-mute");
        st.settings.lock().unwrap().muted_agents.clear();
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-mute-w2", "title_hint": "静音助手恢复验收"
            }),
            EventOrigin::Live,
        );
        assert_eq!(st.pending(), 1);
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
                file: None,
                volume: None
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

    // ---------------- 时段重要例外（本次任务 1） ----------------

    #[test]
    fn dnd_important_bypass_lets_important_alerts_through() {
        let (st, audio_rx) = state();
        let (start, end) = window_covering_now();
        // 免打扰时段与夜间轻声时段同时开着并覆盖当前时刻，例外开关打开。
        *st.settings.lock().unwrap() = Settings {
            dnd_enabled: true,
            dnd_start_min: start,
            dnd_end_min: end,
            quiet_enabled: true,
            quiet_start_min: start,
            quiet_end_min: end,
            dnd_important_bypass: true,
            ..Settings::default()
        };

        // 待确认（级别 2）：时段内照常出声念话——提示音用当档原音（不换轻音），
        // 语音按设置音量全量念（不减半）；卡片照常弹出、照常计数。
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-bypass-imp", "title_hint": "时段例外重要验收"
            }),
            EventOrigin::Live,
        );
        assert!(
            matches!(
                audio_rx.try_recv().unwrap(),
                AudioJob::Sound { level: 2, .. }
            ),
            "例外放行的重要提醒不换轻音"
        );
        assert!(
            matches!(
                audio_rx.try_recv().unwrap(),
                AudioJob::Speak { volume: 80, .. }
            ),
            "例外放行的重要提醒语音不减半"
        );
        assert_eq!(st.pending(), 1, "卡片弹出行为不变：照常计数");
        st.ack_all("test:clear-bypass-imp");

        // 轻级别（已完成）仍被免打扰时段静音。
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "s-bypass-light", "title_hint": "时段例外轻级别验收"
            }),
            EventOrigin::Live,
        );
        assert!(
            matches!(audio_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "轻级别在时段内仍静音"
        );
    }

    #[test]
    fn quiet_important_bypass_only_affects_important_level() {
        // 只开夜间轻声（不开免打扰）：例外对轻声档同样生效，且只对重要级别。
        let (st, audio_rx) = state();
        let (start, end) = window_covering_now();
        *st.settings.lock().unwrap() = Settings {
            quiet_enabled: true,
            quiet_start_min: start,
            quiet_end_min: end,
            dnd_important_bypass: true,
            ..Settings::default()
        };
        // 待确认：不换最轻星号音、语音音量不减半。
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-quiet-imp", "title_hint": "轻声例外重要验收"
            }),
            EventOrigin::Live,
        );
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound { level: 2, .. }
        ));
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Speak { volume: 80, .. }
        ));
        st.ack_all("test:clear-quiet-imp");

        // 完成通报：仍按轻声处理——最轻星号音、语音音量减半（80 → 40）。
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "s-quiet-light", "title_hint": "轻声例外轻级别验收"
            }),
            EventOrigin::Live,
        );
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound {
                level: 1,
                file: None,
                volume: None
            }
        ));
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Speak { volume: 40, .. }
        ));
    }

    #[test]
    fn fullscreen_bypass_pure_logic_only_passes_important_level() {
        // 全屏感知的重要例外（本次任务 2）：全屏判定探不准或开关没开时维持现状。
        assert!(
            crate::win::fullscreen_suppresses(true, true, false, 2),
            "全屏静音开着、例外关着：全屏时一律静音（现状）"
        );
        assert!(
            !crate::win::fullscreen_suppresses(false, true, false, 2),
            "全屏静音关着：不静音"
        );
        // 例外开着：只压轻级别，待确认与出错放行。
        assert!(
            !crate::win::fullscreen_suppresses(true, true, true, 2),
            "待确认在全屏时照常出声"
        );
        assert!(
            !crate::win::fullscreen_suppresses(true, true, true, 3),
            "出错在全屏时照常出声"
        );
        assert!(
            crate::win::fullscreen_suppresses(true, true, true, 1),
            "轻级别在全屏时仍被压住"
        );
        // 非全屏时无论开关怎么配都不静音。
        assert!(!crate::win::fullscreen_suppresses(true, false, false, 2));
        assert!(!crate::win::fullscreen_suppresses(true, false, true, 2));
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

    #[test]
    fn rapid_repeat_threshold_follows_setting_step() {
        let (st, audio_rx) = state();
        // 换到 3 次档：累计第 3 次就报警，不再等第 5 次。
        st.settings.lock().unwrap().rapid_repeat_threshold = 3;
        let event = json!({
            "kind": "event", "agent": "workbuddy", "event": "needs_input",
            "session_id": "s-alarm3", "title_hint": "连响阈值验收"
        });
        st.handle_event(event.clone(), EventOrigin::Live);
        let _ = audio_rx.try_recv().unwrap(); // 提示音
        let _ = audio_rx.try_recv().unwrap(); // 语音
                                              // 第 2 条重复：只累计，不出声。
        st.handle_event(event.clone(), EventOrigin::Live);
        assert!(matches!(
            audio_rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        // 第 3 条重复（累计第 3 次）：达到 3 次档，报警触发。
        st.handle_event(event.clone(), EventOrigin::Live);
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Alarm { level: 2 }
        ));
        // 之后不再重复报。
        st.handle_event(event, EventOrigin::Live);
        assert!(matches!(
            audio_rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
    }

    // ---------------- 同类提醒冷却（1.3 第 9 条） ----------------

    /// 把去重表里某条目的时间老化到 `secs` 秒前，模拟「距上次同类事件已过去 secs 秒」。
    fn age_dedup(state: &AppState, agent: &str, session: &str, event: &str, secs: u64) {
        let mut dedup = state.dedup.lock().unwrap();
        let key = format!("{agent}|{session}|{event}");
        if let Some((at, _, _)) = dedup.get_mut(&key) {
            *at = Instant::now() - Duration::from_secs(secs);
        }
    }

    #[test]
    fn cooldown_windows_follow_setting_steps() {
        // 关：5 秒合并、10 秒条目保留，与原有连发去重完全一致。
        let (merge, ttl) = cooldown_windows(RepeatCooldown::Off);
        assert_eq!(merge, Duration::from_secs(5));
        assert_eq!(ttl, Duration::from_secs(10));
        // 1 分钟 / 5 分钟档：整个冷却期内合并，条目保留略长于窗口便于清理。
        let (merge, ttl) = cooldown_windows(RepeatCooldown::OneMinute);
        assert_eq!(merge, Duration::from_secs(60));
        assert_eq!(ttl, Duration::from_secs(65));
        let (merge, ttl) = cooldown_windows(RepeatCooldown::FiveMinutes);
        assert_eq!(merge, Duration::from_secs(300));
        assert_eq!(ttl, Duration::from_secs(305));
    }

    #[test]
    fn cooldown_on_merges_repeats_within_window() {
        let (st, audio_rx) = state();
        st.settings.lock().unwrap().repeat_cooldown = RepeatCooldown::OneMinute;
        let event = json!({
            "kind": "event", "agent": "workbuddy", "event": "needs_input",
            "session_id": "s-cool", "title_hint": "冷却验收"
        });
        let first = st.handle_event(event.clone(), EventOrigin::Live);
        let rid = first["reminder_id"].as_str().unwrap().to_string();
        let _ = audio_rx.try_recv().unwrap(); // 提示音
        let _ = audio_rx.try_recv().unwrap(); // 语音

        // 30 秒后又来一条同类事件：5 秒合并窗口早已过去，但冷却期内一律并入
        // 已有那条——不弹新卡、不出声，重复计数 ×2 同步到当前卡片与待处理清单。
        age_dedup(&st, "workbuddy", "s-cool", "needs_input", 30);
        let second = st.handle_event(event.clone(), EventOrigin::Live);
        assert_eq!(
            second["deduped"],
            json!(true),
            "冷却期内同类事件并入已有那条"
        );
        assert_eq!(second["reminder_id"], json!(rid), "合并进的是已有那条提醒");
        assert!(
            matches!(audio_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "冷却期内不重复出声"
        );
        let summary = st.current_summary();
        assert_eq!(summary["id"], json!(rid));
        assert_eq!(summary["duplicates"], json!(2), "当前卡片照常显示 ×N");
        assert_eq!(st.pending_items()[0].duplicates, 2, "待处理清单同步 ×N");

        // 仍在冷却期内（50 秒，距首条未满 1 分钟）的再一条：继续并入，×3。
        age_dedup(&st, "workbuddy", "s-cool", "needs_input", 50);
        let third = st.handle_event(event, EventOrigin::Live);
        assert_eq!(third["deduped"], json!(true));
        assert_eq!(st.current_summary()["duplicates"], json!(3));
    }

    #[test]
    fn cooldown_off_keeps_current_5s_merge_only() {
        let (st, _audio_rx) = state();
        assert_eq!(
            st.settings.lock().unwrap().repeat_cooldown,
            RepeatCooldown::Off
        );
        let event = json!({
            "kind": "event", "agent": "workbuddy", "event": "needs_input",
            "session_id": "s-cool-off", "title_hint": "冷却关验收"
        });
        let first = st.handle_event(event.clone(), EventOrigin::Live);
        let first_rid = first["reminder_id"].as_str().unwrap().to_string();
        assert_eq!(first["deduped"], json!(false));
        // 8 秒后（超出 5 秒合并窗口、又没有冷却）：照现状弹新的一条。
        age_dedup(&st, "workbuddy", "s-cool-off", "needs_input", 8);
        let second = st.handle_event(event, EventOrigin::Live);
        assert_eq!(
            second["deduped"],
            json!(false),
            "冷却关时超 5 秒的同类事件照现状弹新的一条"
        );
        // 同会话同事件的旧待处理条目由 push_pending 换成最新一条（现状语义），
        // 清单仍是 1 条，但已不是先前那条。
        assert_eq!(st.pending(), 1);
        assert_ne!(
            st.pending_items()[0].id,
            first_rid,
            "待处理清单里是新的一条"
        );
    }

    #[test]
    fn cooldown_expires_and_normal_alerting_resumes() {
        let (st, audio_rx) = state();
        st.settings.lock().unwrap().repeat_cooldown = RepeatCooldown::OneMinute;
        let event = json!({
            "kind": "event", "agent": "workbuddy", "event": "needs_input",
            "session_id": "s-cool-exp", "title_hint": "冷却过期验收"
        });
        let first = st.handle_event(event.clone(), EventOrigin::Live);
        let rid = first["reminder_id"].as_str().unwrap().to_string();
        let _ = audio_rx.try_recv().unwrap();
        let _ = audio_rx.try_recv().unwrap();

        // 冷却期内：并入已有那条。
        age_dedup(&st, "workbuddy", "s-cool-exp", "needs_input", 30);
        assert_eq!(
            st.handle_event(event.clone(), EventOrigin::Live)["deduped"],
            json!(true)
        );

        // 冷却期过后（距首条已 70 秒 > 1 分钟档）：恢复正常——同类事件
        // 弹新的一条、照常出声；之前累计的重复次数由待处理清单的合并语义接续。
        age_dedup(&st, "workbuddy", "s-cool-exp", "needs_input", 70);
        let after = st.handle_event(event, EventOrigin::Live);
        assert_eq!(after["deduped"], json!(false), "冷却过期恢复正常弹卡");
        assert_ne!(
            after["reminder_id"].as_str().unwrap(),
            rid,
            "冷却过期后是新的一条，不是并入旧的"
        );
        assert!(
            matches!(
                audio_rx.try_recv().unwrap(),
                AudioJob::Sound { level: 2, .. }
            ),
            "冷却过期后新提醒照常出声"
        );
    }

    #[test]
    fn cooldown_does_not_suppress_repeat_alarm() {
        let (st, audio_rx) = state();
        st.settings.lock().unwrap().repeat_cooldown = RepeatCooldown::OneMinute;
        let event = json!({
            "kind": "event", "agent": "workbuddy", "event": "needs_input",
            "session_id": "s-cool-alarm", "title_hint": "冷却与报警联动验收"
        });
        // 第一条：正常出声（提示音 + 语音），重复计数从 1 起算。
        st.handle_event(event.clone(), EventOrigin::Live);
        let _ = audio_rx.try_recv().unwrap();
        let _ = audio_rx.try_recv().unwrap();

        // 再来 4 条重复，分别距首条 10/20/30/40 秒——都在 1 分钟冷却期内、
        // 全被合并不出声；重复计数照常累计，第 4 条重复（累计第 5 次）到
        // 阈值时连响报警照常触发。冷却压的是连环弹卡，压不住报警。
        let mut alarm_fired = false;
        for elapsed in [10u64, 20, 30, 40] {
            age_dedup(&st, "workbuddy", "s-cool-alarm", "needs_input", elapsed);
            let response = st.handle_event(event.clone(), EventOrigin::Live);
            assert_eq!(response["deduped"], json!(true), "冷却期内重复只并入不出声");
            match audio_rx.try_recv() {
                Ok(AudioJob::Alarm { level: 2 }) => {
                    alarm_fired = true;
                    assert_eq!(elapsed, 40, "报警应在累计到第 5 次时触发");
                }
                Ok(job) => panic!("冷却期内重复不应出声，却收到 {job:?}"),
                Err(mpsc::TryRecvError::Empty) => {}
                Err(err) => panic!("音频通道异常断开：{err:?}"),
            }
        }
        assert!(alarm_fired, "冷却期内重复累计到阈值，连响报警照常触发");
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

    // ---------------- 离席语音抑制（1.3-2） ----------------

    #[test]
    fn presence_voice_suppresses_only_while_user_is_active() {
        // 开关没开：永不抑制，照常念。
        assert!(!voice_suppressed_by_presence(false, 3, Some(0)));

        // 开关开了、刚敲过键盘（人在场）：不念话。
        assert!(voice_suppressed_by_presence(true, 3, Some(0)));
        // 阈值按秒计算：3 分钟档下 179 秒仍在场，180 秒整就算离席（恢复照常念）。
        assert!(voice_suppressed_by_presence(true, 3, Some(179)));
        assert!(!voice_suppressed_by_presence(true, 3, Some(180)));

        // 空闲时长探不准（查询失败）：按离席处理——宁可不静音也不误静音。
        assert!(!voice_suppressed_by_presence(true, 3, None));

        // 换档生效：1 分钟档下 61 秒已算离席；10 分钟档下 61 秒仍在场。
        assert!(!voice_suppressed_by_presence(true, 1, Some(61)));
        assert!(voice_suppressed_by_presence(true, 10, Some(61)));
    }

    // ---------------- 重要例外 / 重呼节奏 / 连响阈值 / 会议时长的纯逻辑（本次任务 1–5） ----------------

    #[test]
    fn important_bypass_only_passes_level_two_and_up() {
        // 例外开关没开：任何级别都不放行。
        assert!(!important_bypass_passes(false, 2));
        assert!(!important_bypass_passes(false, 3));
        // 例外开着：只放行重要级别（待确认/出错），轻级别照旧被压住。
        assert!(!important_bypass_passes(true, 1));
        assert!(important_bypass_passes(true, 2));
        assert!(important_bypass_passes(true, 3));
    }

    #[test]
    fn rapid_repeat_hits_exactly_at_threshold_once() {
        // 默认 5 次档：恰好第 5 次触发，此前之后都不再报。
        assert!(!rapid_repeat_hits(1, 5));
        assert!(!rapid_repeat_hits(4, 5));
        assert!(rapid_repeat_hits(5, 5));
        assert!(!rapid_repeat_hits(6, 5), "阈值后不再重复报");
        // 3/10 次档同理。
        assert!(rapid_repeat_hits(3, 3));
        assert!(rapid_repeat_hits(10, 10));
        assert!(!rapid_repeat_hits(9, 10));
        // 阈值探不准（0）：不触发，由保存时的档位回落兜底。
        assert!(!rapid_repeat_hits(5, 0));
    }

    #[test]
    fn realert_pace_params_match_spec_tiers() {
        // 标准（默认）＝现状写死的行为：30 秒首呼、2 分钟升级、3 轮。
        let (first, round, rounds) = realert_pace_params(RealertPace::Standard);
        assert_eq!(first, Duration::from_secs(30));
        assert_eq!(round, Duration::from_secs(2 * 60));
        assert_eq!(rounds, 3);
        // 温和：60 秒首呼、3 分钟升级、2 轮。
        let (first, round, rounds) = realert_pace_params(RealertPace::Gentle);
        assert_eq!(first, Duration::from_secs(60));
        assert_eq!(round, Duration::from_secs(3 * 60));
        assert_eq!(rounds, 2);
        // 执着：30 秒首呼、90 秒升级、5 轮。
        let (first, round, rounds) = realert_pace_params(RealertPace::Persistent);
        assert_eq!(first, Duration::from_secs(30));
        assert_eq!(round, Duration::from_secs(90));
        assert_eq!(rounds, 5);
        // 每档的每轮时长都长于首呼延时：重呼循环里的「本轮余下时间」睡眠不会为负。
        for pace in [
            RealertPace::Gentle,
            RealertPace::Standard,
            RealertPace::Persistent,
        ] {
            let (first, round, _) = realert_pace_params(pace);
            assert!(round > first, "{pace:?} 档的每轮时长应长于首呼延时");
        }
    }

    #[test]
    fn meeting_mins_clamp_to_known_tiers() {
        // 托盘菜单的 30 分钟/1 小时/2 小时三档原样保留（第三档 120 分钟）。
        for mins in [30u64, 60, 120] {
            assert_eq!(clamp_meeting_mins(mins), mins);
        }
        // 旧的 180 分钟档不再合法，与其他界外值一样回到默认 1 小时。
        assert_eq!(clamp_meeting_mins(0), 60);
        assert_eq!(clamp_meeting_mins(45), 60);
        assert_eq!(clamp_meeting_mins(180), 60);
        assert_eq!(clamp_meeting_mins(300), 60);
    }

    #[test]
    fn window_remaining_mins_counts_inside_and_crosses_midnight() {
        // 普通窗口：剩余分钟到窗口结束为止（半开区间，起始那一分钟还在窗口内）。
        assert_eq!(window_remaining_mins(600, 600, 660), Some(60));
        assert_eq!(window_remaining_mins(659, 600, 660), Some(1));
        // 窗口外（结束那分钟起已出窗）与空窗口：None。
        assert_eq!(window_remaining_mins(660, 600, 660), None);
        assert_eq!(window_remaining_mins(599, 600, 660), None);
        assert_eq!(window_remaining_mins(100, 100, 100), None);
        // 跨零点窗口（22:00–07:00）：绕回计算。
        assert_eq!(
            window_remaining_mins(22 * 60, 22 * 60, 7 * 60),
            Some(9 * 60)
        );
        assert_eq!(
            window_remaining_mins(23 * 60 + 30, 22 * 60, 7 * 60),
            Some(7 * 60 + 30)
        );
        assert_eq!(window_remaining_mins(6 * 60, 22 * 60, 7 * 60), Some(60));
        // 跨零点窗口外（07:00–22:00 之间）：None。
        assert_eq!(window_remaining_mins(12 * 60, 22 * 60, 7 * 60), None);
    }

    /// 免打扰与夜间轻声的公开口径：开启且在窗口内时报「生效中」并带剩余秒数；
    /// 开关关着或窗口外时如实报不生效、剩余为空。用「一定包含现在」的窗口，
    /// 不绑死任何一台机器的时钟。
    #[test]
    fn dnd_and_quiet_active_expose_state_and_remaining() {
        let (st, _audio_rx) = state();
        // 默认关：不生效、无剩余。
        assert!(!st.dnd_active());
        assert_eq!(st.dnd_remaining_secs(), None);
        assert!(!st.quiet_active());
        assert_eq!(st.quiet_remaining_secs(), None);

        // 免打扰开着且窗口盖住现在：生效中，剩余秒数在窗口长度内。
        let (start, end) = window_covering_now();
        {
            let mut s = st.settings.lock().unwrap();
            s.dnd_enabled = true;
            s.dnd_start_min = start;
            s.dnd_end_min = end;
        }
        assert!(st.dnd_active());
        let secs = st.dnd_remaining_secs().expect("窗口内应有剩余秒数");
        assert!(
            secs > 0 && secs <= 2 * 60,
            "盖住现在的 2 分钟窗口剩余应在 0–120 秒，实际 {secs}"
        );

        // 窗口挪走（结束时刻等于开始时刻＝空窗口）：不生效。
        {
            let mut s = st.settings.lock().unwrap();
            s.dnd_start_min = s.dnd_end_min;
        }
        assert!(!st.dnd_active());
        assert_eq!(st.dnd_remaining_secs(), None);

        // 夜间轻声同理。
        let (start, end) = window_covering_now();
        {
            let mut s = st.settings.lock().unwrap();
            s.quiet_enabled = true;
            s.quiet_start_min = start;
            s.quiet_end_min = end;
        }
        assert!(st.quiet_active());
        let secs = st.quiet_remaining_secs().expect("窗口内应有剩余秒数");
        assert!(
            secs > 0 && secs <= 2 * 60,
            "盖住现在的 2 分钟窗口剩余应在 0–120 秒，实际 {secs}"
        );
        // 开关关掉：立即恢复「不生效」。
        st.settings.lock().unwrap().quiet_enabled = false;
        assert!(!st.quiet_active());
        assert_eq!(st.quiet_remaining_secs(), None);
    }

    // ---------------- 语音念详情的截断 ----------------

    #[test]
    fn speech_excerpt_takes_exact_chars_without_ellipsis() {
        assert_eq!(speech_excerpt("一二三四五", 3), "一二三");
        assert_eq!(speech_excerpt("短", 30), "短");
        assert_eq!(speech_excerpt("", 30), "");
    }

    // ---------------- 第 2 波：播报内容格式与播报方式 ----------------

    /// 造一条提醒：语音文案测试只关心项目名、标题与事件，其余字段凑齐即可。
    fn reminder_for_speech(event: &str, project: &str, title: &str) -> Reminder {
        Reminder {
            id: "speech-test".into(),
            agent: "workbuddy".into(),
            agent_name: "WorkBuddy".into(),
            event: event.into(),
            event_label: event_label(event).to_string(),
            level: 1,
            title: title.into(),
            project: project.into(),
            session_id: "speech-session".into(),
            session_short: "sh0rt".into(),
            cwd: r"E:\proj-a".into(),
            handoff: String::new(),
            message: String::new(),
            occurred_at: util::now_iso(),
            duplicates: 1,
            transient: false,
            tool_confirm: None,
            privacy_masked: None,
        }
    }

    /// 项目名占位判定（第 4 波扩成三语）：空串（空目录状态）、简中「本机 /
    /// 未命名项目」、繁中「本機 / 未命名專案」、英文「This device / Unnamed
    /// project / Local / Untitled Project」（英文变体大小写不敏感）与防窥
    /// 占位「已隐藏 / 已隱藏 / Hidden」（含首尾空白）都不算真实项目名，返回
    /// None；正常项目名原样返回。
    #[test]
    fn speech_project_name_skips_placeholder_names() {
        assert_eq!(speech_project_name("proj-a"), Some("proj-a"));
        assert_eq!(speech_project_name("  agentbell "), Some("agentbell"));
        assert_eq!(speech_project_name(""), None);
        assert_eq!(speech_project_name("   "), None);
        // 简中留底占位词（现状）。
        assert_eq!(speech_project_name("本机"), None);
        assert_eq!(speech_project_name("未命名项目"), None);
        assert_eq!(speech_project_name("  本机  "), None);
        // 繁中留底写法。
        assert_eq!(speech_project_name("本機"), None);
        assert_eq!(speech_project_name("未命名專案"), None);
        // 程序自报的英文占位（测试提醒在英文档自报 This device）。
        assert_eq!(speech_project_name("This device"), None);
        assert_eq!(speech_project_name("Unnamed project"), None);
        // 日语与西班牙语占位。
        assert_eq!(speech_project_name("この PC"), None);
        assert_eq!(speech_project_name("無題プロジェクト"), None);
        assert_eq!(speech_project_name("Este equipo"), None);
        assert_eq!(speech_project_name("Proyecto sin nombre"), None);
        assert_eq!(
            speech_project_name("proyecto sin nombre"),
            None,
            "ASCII 占位大小写不敏感"
        );
        // 任务书点名的英文变体：大小写不敏感。
        assert_eq!(speech_project_name("Local"), None);
        assert_eq!(speech_project_name("local"), None);
        assert_eq!(speech_project_name("Untitled Project"), None);
        assert_eq!(speech_project_name("UNTITLED PROJECT"), None);
        // 防窥占位（三语形态）。
        assert_eq!(speech_project_name("已隐藏"), None);
        assert_eq!(speech_project_name("已隱藏"), None);
        assert_eq!(speech_project_name("Hidden"), None);
    }

    /// 播报内容格式三档的文案拼装：极简只念「助手 + 状态」；标准（默认，
    /// 现状）带对话标题；含项目名在开头多念「在 项目名」。
    #[test]
    fn speech_format_variants_shape_the_text() {
        let (st, _audio_rx) = state();
        // 语言档显式锁简中：断言与改动前逐字一致，不随测试机的系统语言漂移。
        st.settings.lock().unwrap().ui_language = crate::settings::UiLanguage::ZhCn;
        let reminder = reminder_for_speech("completed", "proj-a", "修复构建脚本");

        st.settings.lock().unwrap().voice_speech_format = VoiceSpeechFormat::Standard;
        assert_eq!(
            st.build_speech(&reminder),
            "WorkBuddy 已完成，对话《修复构建脚本》",
            "标准档＝现状拼装，一字不差"
        );

        st.settings.lock().unwrap().voice_speech_format = VoiceSpeechFormat::Minimal;
        assert_eq!(
            st.build_speech(&reminder),
            "WorkBuddy 已完成",
            "极简档只念助手名与状态"
        );

        st.settings.lock().unwrap().voice_speech_format = VoiceSpeechFormat::WithProject;
        assert_eq!(
            st.build_speech(&reminder),
            "WorkBuddy 在 proj-a 已完成，对话《修复构建脚本》",
            "含项目名档在开头多念项目名"
        );
    }

    /// 语音话术三语（复核第 3 条）：英文档按英文模板拼句（事件话术换成英文
    /// 念法、占位助手名翻译、标题是外部原文原样）；繁中档换繁中用词；标准
    /// 档与含项目名档都走模板；详情追加的连接词也随语言换。
    #[test]
    fn speech_builds_in_current_language() {
        use crate::settings::UiLanguage;
        let (st, _audio_rx) = state();
        // 英文 · 标准档：助手品牌名不翻、事件话术换英文。
        st.settings.lock().unwrap().ui_language = UiLanguage::En;
        st.settings.lock().unwrap().voice_speech_format = VoiceSpeechFormat::Standard;
        let reminder = reminder_for_speech("completed", "proj-a", "修复构建脚本");
        assert_eq!(
            st.build_speech(&reminder),
            "WorkBuddy has finished in conversation \"修复构建脚本\"",
            "英文标准档模板"
        );
        // 英文 · 含项目名档。
        st.settings.lock().unwrap().voice_speech_format = VoiceSpeechFormat::WithProject;
        assert_eq!(
            st.build_speech(&reminder),
            "WorkBuddy has finished in proj-a, conversation \"修复构建脚本\"",
            "英文含项目名档模板"
        );
        // 英文 · 占位助手名翻译 + 待确认详情。
        let mut needs = reminder_for_speech("needs_input", "", "清单验收");
        needs.agent_name = "通用".into();
        needs.message = "请确认是否继续执行".into();
        assert_eq!(
            st.build_speech(&needs),
            "Generic needs your input in conversation \"清单验收\", details: 请确认是否继续执行",
            "英文档详情以 details: 连接"
        );
        // 繁中档：事件话术与占位助手名换繁中，标题原样。
        st.settings.lock().unwrap().ui_language = UiLanguage::ZhTw;
        st.settings.lock().unwrap().voice_speech_format = VoiceSpeechFormat::Standard;
        assert_eq!(
            st.build_speech(&needs),
            "一般 需要你確認，對話《清单验收》，要確認的是请确认是否继续执行",
            "繁中标准档模板与详情连接词"
        );
    }

    /// 含项目名档的占位省略：没有真实项目名的提醒自动退回标准念法，
    /// 不念「在本机」「在未命名项目」这类废话；正常项目名照常带上。
    #[test]
    fn speech_with_project_omits_placeholder_names() {
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().ui_language = crate::settings::UiLanguage::ZhCn;
        st.settings.lock().unwrap().voice_speech_format = VoiceSpeechFormat::WithProject;
        for project in ["", "本机", "未命名项目"] {
            let reminder = reminder_for_speech("completed", project, "标题");
            assert_eq!(
                st.build_speech(&reminder),
                "WorkBuddy 已完成，对话《标题》",
                "占位项目名「{project}」应自动省略"
            );
        }
        let reminder = reminder_for_speech("completed", "proj-a", "标题");
        assert_eq!(
            st.build_speech(&reminder),
            "WorkBuddy 在 proj-a 已完成，对话《标题》"
        );
    }

    /// 五语播报拼句 + 占位项目跳过（第 4 波自动检查，12-03 补日文、西文两档）：
    /// 简中 / 繁中 / 英文 / 日文 / 西文五档的含项目名念法各拼一句真实项目名；
    /// 各语言的占位项目名（简中「本机 / 未命名项目」、繁中「本機 / 未命名專案」、
    /// 英文「This device / Unnamed project / Local / Untitled Project」、日文
    /// 「この PC / 無題プロジェクト」、西文「Este equipo / Proyecto sin nombre」）
    /// 在任何语言档下都自动省略，绝不念出占位词。
    #[test]
    fn speech_placeholder_projects_skipped_in_five_languages() {
        use crate::settings::UiLanguage;
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().voice_speech_format = VoiceSpeechFormat::WithProject;

        // 简中档：真实项目名照念，占位词（含繁中/英文写法）全部省略。
        st.settings.lock().unwrap().ui_language = UiLanguage::ZhCn;
        assert_eq!(
            st.build_speech(&reminder_for_speech("completed", "proj-a", "标题")),
            "WorkBuddy 在 proj-a 已完成，对话《标题》"
        );
        for project in [
            "",
            "本机",
            "未命名项目",
            "本機",
            "未命名專案",
            "This device",
            "Unnamed project",
            "Local",
        ] {
            assert_eq!(
                st.build_speech(&reminder_for_speech("completed", project, "标题")),
                "WorkBuddy 已完成，对话《标题》",
                "简中档占位项目「{project}」应省略"
            );
        }

        // 繁中档：模板换繁中用词，占位词同样全省略。
        st.settings.lock().unwrap().ui_language = UiLanguage::ZhTw;
        assert_eq!(
            st.build_speech(&reminder_for_speech("completed", "proj-a", "標題")),
            "WorkBuddy 在 proj-a 已完成，對話《標題》"
        );
        for project in [
            "",
            "本机",
            "未命名项目",
            "本機",
            "未命名專案",
            "This device",
            "Local",
        ] {
            assert_eq!(
                st.build_speech(&reminder_for_speech("completed", project, "標題")),
                "WorkBuddy 已完成，對話《標題》",
                "繁中档占位项目「{project}」应省略"
            );
        }

        // 英文档：模板换英文，占位词（含大小写变体）全省略——测试提醒在英文
        // 档自报的项目名正是 This device，不识别会念出「in This device」。
        st.settings.lock().unwrap().ui_language = UiLanguage::En;
        assert_eq!(
            st.build_speech(&reminder_for_speech("completed", "proj-a", "Title")),
            "WorkBuddy has finished in proj-a, conversation \"Title\""
        );
        for project in [
            "",
            "本机",
            "未命名项目",
            "本機",
            "未命名專案",
            "This device",
            "Unnamed project",
            "Local",
            "Untitled Project",
        ] {
            assert_eq!(
                st.build_speech(&reminder_for_speech("completed", project, "Title")),
                "WorkBuddy has finished in conversation \"Title\"",
                "英文档占位项目「{project}」应省略"
            );
        }

        // 日文档：模板换日文，日文占位词（连同简中 / 英文 / 西文写法）同样全省略。
        st.settings.lock().unwrap().ui_language = UiLanguage::Ja;
        assert_eq!(
            st.build_speech(&reminder_for_speech("completed", "proj-a", "タイトル")),
            "proj-a で WorkBuddyが完了しました。会話「タイトル」"
        );
        for project in [
            "",
            "本机",
            "この PC",
            "無題プロジェクト",
            "This device",
            "Este equipo",
        ] {
            assert_eq!(
                st.build_speech(&reminder_for_speech("completed", project, "タイトル")),
                "WorkBuddyが完了しました。会話「タイトル」",
                "日文档占位项目「{project}」应省略"
            );
        }

        // 西文档：模板换西文，西文占位词（连同简中 / 英文 / 日文写法）同样全省略。
        st.settings.lock().unwrap().ui_language = UiLanguage::Es;
        assert_eq!(
            st.build_speech(&reminder_for_speech("completed", "proj-a", "Título")),
            "WorkBuddy ha terminado en proj-a, conversación \"Título\""
        );
        for project in [
            "",
            "本机",
            "Este equipo",
            "Proyecto sin nombre",
            "This device",
            "この PC",
        ] {
            assert_eq!(
                st.build_speech(&reminder_for_speech("completed", project, "Título")),
                "WorkBuddy ha terminado en la conversación \"Título\"",
                "西文档占位项目「{project}」应省略"
            );
        }
    }

    /// 英文播报的按词截断（第 4 波自动检查）：超长时截到最后一个完整单词，
    /// 绝不截半个单词；没有空格可退时按字符硬截；短句原样保留。
    #[test]
    fn speech_word_excerpt_breaks_at_word_boundary() {
        // 15 字符恰好切在单词中间：回退到完整词「three」结尾。
        assert_eq!(
            speech_word_excerpt("one two three four five", 15),
            "one two three"
        );
        // 多余的空格不留在结尾。
        assert_eq!(speech_word_excerpt("alpha beta gamma", 11), "alpha beta");
        // 没超过上限：原样返回。
        assert_eq!(speech_word_excerpt("short words", 30), "short words");
        assert_eq!(
            speech_word_excerpt("exactly twenty-one chars", 24),
            "exactly twenty-one chars"
        );
        // 超长单个长词（没有空格可退）：按字符硬截。
        assert_eq!(
            speech_word_excerpt("abcdefghijklmnopqrstuvwxyz", 10),
            "abcdefghij"
        );
        // 空串原样。
        assert_eq!(speech_word_excerpt("", 20), "");
    }

    /// 英文档播报放宽截断上限并按词边界（第 4 波自动检查）：对话标题从 20 字
    /// 放宽到约 50 字符、详情从 30 字放宽到约 90 字符，截断都落在完整单词上
    /// （53 字符的标题截到第 50 字符处正好落在 staging 单词中间，回退成完整
    /// 词「for」；详情在第 90 字符处落在 please 中间，回退成「bucket,」）；
    /// 中文两档保持现状的 20 字 / 30 字硬截。
    #[test]
    fn english_speech_uses_wider_word_bound_truncation() {
        use crate::settings::UiLanguage;
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().voice_speech_format = VoiceSpeechFormat::Standard;
        st.settings.lock().unwrap().voice_details = true;
        let mut reminder = reminder_for_speech("needs_input", "", "需要确认");
        reminder.title = "Fix the deployment pipeline configuration for staging".into();
        reminder.message =
            "The deployment pipeline failed while uploading build artifacts to the storage bucket, please retry".into();
        // 英文档：标题保留到 50 字符内的最后一个完整词，半个词不出现。
        st.settings.lock().unwrap().ui_language = UiLanguage::En;
        assert_eq!(
            st.build_speech(&reminder),
            concat!(
                "WorkBuddy needs your input in conversation ",
                "\"Fix the deployment pipeline configuration for\", ",
                "details: The deployment pipeline failed while uploading build artifacts ",
                "to the storage bucket,"
            ),
            "英文档标题 50 字符词边界、详情 90 字符词边界"
        );
        // 单独核对截断函数与上限：截出的内容都短于上限且不以半个词收尾。
        let cut_title = speech_word_excerpt(&reminder.title, 50);
        assert_eq!(cut_title, "Fix the deployment pipeline configuration for");
        assert_eq!(
            speech_word_excerpt(&reminder.message, 90),
            "The deployment pipeline failed while uploading build artifacts to the storage bucket,"
        );
        // 同一提醒切回简中：仍是现状的 20 字 / 30 字硬截（标题带省略号）。
        st.settings.lock().unwrap().ui_language = UiLanguage::ZhCn;
        let zh_speech = st.build_speech(&reminder);
        assert_eq!(
            zh_speech,
            concat!(
                "WorkBuddy 需要你确认，对话《Fix the deployment …》，",
                "要确认的是The deployment pipeline failed"
            ),
            "简中档保持 20 字硬截（带省略号）与 30 字详情"
        );
    }

    /// 播报方式（第 2 波）传导到语音任务：默认「依次念完」不带打断标志
    /// （与现状完全一致）；切到「只念最新一条」后每条语音都带打断标志。
    #[test]
    fn queue_mode_interrupt_marks_speak_jobs() {
        let (st, audio_rx) = state();

        st.handle_event(
            json!({
                "kind": "event", "id": "q-1", "agent": "workbuddy", "event": "needs_input",
                "session_id": "q-sequential", "title_hint": "依次念完验收"
            }),
            EventOrigin::Live,
        );
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound { .. }
        ));
        let AudioJob::Speak { interrupt, .. } = audio_rx.try_recv().unwrap() else {
            panic!("应有语音任务");
        };
        assert!(!interrupt, "默认播报方式（依次念完）不打断");

        st.settings.lock().unwrap().voice_queue_mode = VoiceQueueMode::InterruptLatest;
        st.handle_event(
            json!({
                "kind": "event", "id": "q-2", "agent": "workbuddy", "event": "needs_input",
                "session_id": "q-interrupt", "title_hint": "打断验收"
            }),
            EventOrigin::Live,
        );
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound { .. }
        ));
        let AudioJob::Speak { interrupt, .. } = audio_rx.try_recv().unwrap() else {
            panic!("应有语音任务");
        };
        assert!(interrupt, "「只念最新一条」应给语音任务带上打断标志");
    }

    // ---------------- 一键暂停（2.6） ----------------

    #[test]
    fn pause_toggles_mute_state_and_blocks_audio() {
        let (st, audio_rx) = state();
        assert!(!st.paused_active());
        assert!(!st.is_muted());

        assert!(st.toggle_pause(), "第一次切换应进入暂停");
        assert!(st.is_muted(), "一键暂停应算静音中");

        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-pause", "title_hint": "暂停验收"
            }),
            EventOrigin::Live,
        );
        // 完全无声不念话，但卡片照常入账计数。
        assert_eq!(st.pending(), 1);
        assert!(matches!(
            audio_rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));

        assert!(!st.toggle_pause(), "再点一次应恢复");
        assert!(!st.is_muted());
    }

    #[test]
    fn unmuting_clears_pause_too() {
        let (st, _audio_rx) = state();
        st.toggle_pause();
        assert!(st.is_muted());
        // 「取消静音」与命令行的 unmute 都走这里：应一并恢复一键暂停。
        st.mute_for_minutes(0);
        assert!(!st.paused_active());
        assert!(!st.is_muted());
    }

    // ---------------- 会议模式（3.7） ----------------

    #[test]
    fn meeting_mode_mutes_voice_and_lightens_sound() {
        let (st, audio_rx) = state();
        let tier = temp_wav("meeting", b"RIFF\x20\x00\x00\x00WAVEfmt ");
        let mut settings = Settings::default();
        settings.sound_file_needs_input = Some(tier.to_string_lossy().into_owned());
        *st.settings.lock().unwrap() = settings;

        st.start_meeting_mode(60);
        assert!(st.meeting_active());
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-meet", "title_hint": "会议模式验收"
            }),
            EventOrigin::Live,
        );
        // 提示音一律换成最轻的系统星号音；自定义音与语音都跳过，卡片照常入账。
        assert_eq!(st.pending(), 1);
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound {
                level: 1,
                file: None,
                volume: None
            }
        ));
        assert!(matches!(
            audio_rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));

        // 关闭会议模式：提前恢复，行为回到原设置（当档自定义音 + 语音照念）。
        st.cancel_meeting_mode();
        assert!(!st.meeting_active());
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-meet2", "title_hint": "会议模式验收二"
            }),
            EventOrigin::Live,
        );
        let AudioJob::Sound {
            level,
            file,
            volume: _,
        } = audio_rx.try_recv().unwrap()
        else {
            panic!("恢复后应有提示音");
        };
        assert_eq!(level, 2);
        assert_eq!(
            file.as_deref(),
            Some(tier.as_path()),
            "恢复后用回当档自定义音"
        );
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Speak { .. }
        ));
        let _ = std::fs::remove_dir_all(tier.parent().unwrap());
    }

    #[test]
    fn meeting_mode_follows_selected_duration() {
        let (st, _audio_rx) = state();
        // 30 分钟档：剩余应在 29–30 分钟之间（毫秒级误差忽略不计）。
        st.start_meeting_mode(30);
        assert!(st.meeting_active());
        let secs = st.meeting_remaining_secs().unwrap();
        assert!(
            (29 * 60..=30 * 60).contains(&secs),
            "30 分钟档剩余应在 1740–1800 秒之间，实际 {secs}"
        );

        // 开启中换时长：重新计时为 2 小时档（120 分钟，第三档统一口径）；
        // 上一轮的到点定时对不上截止时刻自然空转。
        st.start_meeting_mode(120);
        let secs = st.meeting_remaining_secs().unwrap();
        assert!(
            (119 * 60..=120 * 60).contains(&secs),
            "2 小时档剩余应在 7140–7200 秒之间，实际 {secs}"
        );

        // 「关闭会议模式」：立即恢复；未开启时再点一次只是空动作。
        st.cancel_meeting_mode();
        assert!(!st.meeting_active());
        assert_eq!(st.meeting_remaining_secs(), None);
        st.cancel_meeting_mode();
        assert!(!st.meeting_active());
    }

    // ---------------- 托盘角标与悬停文字（4.1） ----------------

    #[test]
    fn badge_kind_follows_pending_mute_and_ack() {
        let (st, _audio_rx) = state();
        assert_eq!(st.tray_badge_kind(), None, "清零还原默认图标");

        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-badge", "title_hint": "角标验收"
            }),
            EventOrigin::Live,
        );
        assert_eq!(st.tray_badge_kind(), Some(TrayBadge::NeedsInput));

        // 出错提醒进入待处理清单后角标转红。
        *st.settings.lock().unwrap() = Settings {
            notify_errors: true,
            ..Settings::default()
        };
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "error",
                "session_id": "s-badge-err", "title_hint": "角标验收出错"
            }),
            EventOrigin::Live,
        );
        assert_eq!(st.tray_badge_kind(), Some(TrayBadge::Error));

        // 限时静音显示灰色。
        st.mute_for_minutes(30);
        assert_eq!(st.tray_badge_kind(), Some(TrayBadge::Muted));
        // 一键暂停同样显示灰色。
        st.mute_for_minutes(0);
        st.toggle_pause();
        assert_eq!(st.tray_badge_kind(), Some(TrayBadge::Muted));
        st.toggle_pause();

        // 确认清零还原默认。
        st.ack_all("test:badge-clear");
        assert_eq!(st.tray_badge_kind(), None);
    }

    #[test]
    fn tray_text_mentions_count_and_modes() {
        let (st, _audio_rx) = state();
        assert_eq!(st.tray_status_text(), "AgentBell");

        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-text", "title_hint": "文字验收"
            }),
            EventOrigin::Live,
        );
        assert_eq!(st.tray_status_text(), "AgentBell（1 条待处理）");

        st.start_meeting_mode(60);
        let text = st.tray_status_text();
        assert!(text.contains("会议模式"), "{text}");
        assert!(text.contains("剩余约 60 分钟"), "{text}");
        assert!(text.contains("1 条待处理"), "{text}");

        // 暂停优先于会议模式显示（完全无声是更强一档）。
        st.toggle_pause();
        let text = st.tray_status_text();
        assert!(text.contains("已暂停提醒"), "{text}");
        st.toggle_pause();
        st.cancel_meeting_mode();
        assert_eq!(st.tray_status_text(), "AgentBell（1 条待处理）");
    }

    #[test]
    fn badge_digits_cap_at_99() {
        assert_eq!(badge_digits(0), vec![0]);
        assert_eq!(badge_digits(3), vec![3]);
        assert_eq!(badge_digits(12), vec![1, 2]);
        assert_eq!(badge_digits(100), vec![9, 9]);
    }

    #[test]
    fn draw_tray_badge_paints_color_digit_and_ring() {
        let (w, h) = (32u32, 32u32);
        let base = vec![0u8; (w * h * 4) as usize];
        let drawn = draw_tray_badge(&base, w, h, TrayBadge::NeedsInput, 3);

        let px = |img: &[u8], x: u32, y: u32| -> [u8; 4] {
            let o = ((y * w + x) * 4) as usize;
            [img[o], img[o + 1], img[o + 2], img[o + 3]]
        };
        // r = 32/4 = 8，圆心 (22,22)。(22,16) 在圆内、数字之外：琥珀底色。
        assert_eq!(px(&drawn, 22, 16), [245, 158, 11, 255]);
        // 数字「3」的中段横笔：白色。
        assert_eq!(px(&drawn, 22, 22), [255, 255, 255, 255]);
        // 描边圈：白色。
        assert_eq!(px(&drawn, 29, 22), [255, 255, 255, 255]);
        // 圆外保持原图（透明）。
        assert_eq!(px(&drawn, 2, 2), [0, 0, 0, 0]);

        // 两位数字仍画得进圆里：计数 100 按 99 显示，「9」的顶横笔为白色。
        let drawn99 = draw_tray_badge(&base, w, h, TrayBadge::Error, 100);
        assert_eq!(px(&drawn99, 20, 20), [255, 255, 255, 255]);
        assert_eq!(px(&drawn99, 22, 16), [239, 68, 68, 255]);
    }

    // ---------------- 停留时长与待确认自动收起（2.1 / 2.2） ----------------

    /// 造一条用于展示形态判断的提醒。
    fn make_reminder(event: &str) -> Reminder {
        Reminder {
            id: format!("t-{event}"),
            agent: "workbuddy".into(),
            agent_name: "WorkBuddy".into(),
            event: event.into(),
            event_label: event_label(event).to_string(),
            level: level_for(event),
            title: "测试标题".into(),
            project: "测试项目".into(),
            session_id: "t-session".into(),
            session_short: "t-sess".into(),
            cwd: String::new(),
            handoff: String::new(),
            message: String::new(),
            occurred_at: util::now_iso(),
            duplicates: 1,
            transient: false,
            tool_confirm: None,
            privacy_masked: None,
        }
    }

    #[test]
    fn auto_hide_secs_follows_setting_and_reminder_kind() {
        let (st, _audio_rx) = state();
        let completed = make_reminder("completed");
        let notify = make_reminder("notify");
        let needs = make_reminder("needs_input");
        let error = make_reminder("error");
        let mut transient = make_reminder("notify");
        transient.transient = true;

        // 默认：普通提醒 8 秒收起；待确认与常驻出错不收起。
        assert_eq!(st.auto_hide_secs_for(&completed), 8);
        assert_eq!(st.auto_hide_secs_for(&notify), 8);
        assert_eq!(st.auto_hide_secs_for(&needs), 0, "待确认默认常驻");
        assert_eq!(st.auto_hide_secs_for(&error), 0, "常驻出错卡不自动收起");

        // 换档：普通提醒跟随设置；0 表示不自动收起；临时提醒同按停留时长。
        st.settings.lock().unwrap().auto_hide_secs = 30;
        assert_eq!(st.auto_hide_secs_for(&completed), 30);
        st.settings.lock().unwrap().auto_hide_secs = 0;
        assert_eq!(st.auto_hide_secs_for(&completed), 0);
        st.settings.lock().unwrap().auto_hide_secs = 15;
        assert_eq!(st.auto_hide_secs_for(&transient), 15);

        // 「待确认也自动收起」打开后按停留时长；出错卡仍不收起。
        let mut s = Settings::default();
        s.needs_input_auto_hide = true;
        s.auto_hide_secs = 15;
        *st.settings.lock().unwrap() = s;
        assert_eq!(st.auto_hide_secs_for(&needs), 15);
        assert_eq!(st.auto_hide_secs_for(&error), 0);
    }

    #[test]
    fn collapse_hides_card_but_keeps_pending_and_tray_count() {
        let (st, _audio_rx) = state();
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-collapse", "title_hint": "收起验收"
            }),
            EventOrigin::Live,
        );
        let rid = response["reminder_id"].as_str().unwrap().to_string();
        assert_eq!(st.pending(), 1);
        assert!(st.current_summary().is_object());

        // 收起：卡片视图没了，但提醒仍在待处理清单里，托盘文字照常报数。
        st.collapse(&rid, "test:collapse");
        assert_eq!(st.pending(), 1, "收起不该清掉待处理清单");
        assert!(st.current_summary().is_null(), "当前卡片应已收起");
        assert!(st.tray_status_text().contains("1 条待处理"));

        // 再收一次（定时器重复触发的情况）没有副作用。
        st.collapse(&rid, "test:collapse-again");
        assert_eq!(st.pending(), 1);
        assert!(st.current_summary().is_null());
    }

    #[test]
    fn collapse_ignores_other_reminders() {
        let (st, _audio_rx) = state();
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-coll-a", "title_hint": "收起验收甲"
            }),
            EventOrigin::Live,
        );
        // 收起一个不存在的 id：当前卡片与待处理清单都不动。
        st.collapse("no-such-id", "test:miss");
        assert!(st.current_summary().is_object());
        assert_eq!(st.pending(), 1);
    }

    // ---------------- 轻量提示条（4.4） ----------------

    #[test]
    fn light_bar_only_for_normal_level_with_setting_on() {
        let (st, _audio_rx) = state();
        let completed = make_reminder("completed");
        let notify = make_reminder("notify");
        let needs = make_reminder("needs_input");
        let error = make_reminder("error");
        let mut transient = make_reminder("notify");
        transient.transient = true;

        // 默认全部走完整卡片。
        for r in [&completed, &notify, &needs, &error, &transient] {
            assert!(!st.uses_light_bar(r), "默认弹完整卡片");
        }

        // 选了轻量条：普通级别走细条；待确认、出错与临时提醒仍走完整卡片。
        st.settings.lock().unwrap().normal_style = NormalStyle::Bar;
        assert!(st.uses_light_bar(&completed));
        assert!(st.uses_light_bar(&notify));
        assert!(!st.uses_light_bar(&needs), "待确认仍走完整卡片");
        assert!(!st.uses_light_bar(&error), "出错仍走完整卡片");
        assert!(!st.uses_light_bar(&transient), "临时提醒仍走完整卡片");
    }

    #[test]
    fn bar_rearm_bumps_epoch_to_invalidate_old_timer() {
        let (st, _audio_rx) = state();
        st.arm_bar_autohide("r1");
        let epoch_after_first = *st.bar_epoch.lock().unwrap();
        st.arm_bar_autohide("r2");
        assert_eq!(
            *st.bar_epoch.lock().unwrap(),
            epoch_after_first + 1,
            "重新展示应使旧滑走定时报废"
        );
    }

    /// 细横条停留秒数换算（形态细节 1）：三档与默认值，滑走等待跟着设置走。
    #[test]
    fn bar_linger_duration_follows_setting_secs() {
        assert_eq!(bar_linger_duration(3), Duration::from_secs(3));
        assert_eq!(bar_linger_duration(5), Duration::from_secs(5));
        assert_eq!(bar_linger_duration(8), Duration::from_secs(8));
        // 默认 5 秒＝原有写死的滑走时长（现状行为不变）。
        assert_eq!(
            bar_linger_duration(Settings::default().bar_linger_secs),
            Duration::from_secs(5)
        );
    }

    // ---------------- 历史留底与回看（4.6 第一步） ----------------

    #[test]
    fn accepted_events_are_appended_to_history() {
        let (st, _audio_rx) = state();
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-hist-1", "title_hint": "留底验收"
            }),
            EventOrigin::Live,
        );
        let rid = response["reminder_id"].as_str().unwrap().to_string();
        let entries = st.history_entries();
        assert_eq!(entries.len(), 1, "入账一条就留底一条");
        let entry = &entries[0];
        assert_eq!(entry.id, rid);
        assert_eq!(entry.agent, "workbuddy");
        assert!(!entry.occurred_at.is_empty(), "记录带发生时间");
        assert_eq!(
            entry.handoff, "session",
            "落点信息一并留底，点击条目才能回到对应对话"
        );
        // 按 id 找回（回看条目点击回跳的数据来源）。
        assert_eq!(st.history_find(&rid).unwrap().id, rid);
    }

    #[test]
    fn deduped_and_suppressed_events_are_not_appended() {
        let (st, _audio_rx) = state();
        let event = json!({
            "kind": "event", "agent": "workbuddy", "event": "needs_input",
            "session_id": "s-hist-dedup", "title_hint": "留底去重验收"
        });
        st.handle_event(event.clone(), EventOrigin::Live);
        assert_eq!(st.history_entries().len(), 1);
        // 5 秒内的重复连发：去重命中，不再追加。
        st.handle_event(event, EventOrigin::Live);
        assert_eq!(st.history_entries().len(), 1, "去重命中的重复不另立一条");

        // 出错提醒默认关（未入账）：不弹卡不出声不计数，也不留底。
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "error",
                "session_id": "s-hist-err", "title_hint": "留底静默验收"
            }),
            EventOrigin::Live,
        );
        assert_eq!(st.history_entries().len(), 1);
    }

    #[test]
    fn startup_replay_events_are_appended_too() {
        let (st, _audio_rx) = state();
        st.handle_event(
            json!({
                "kind": "event", "agent": "zcode", "event": "needs_input",
                "session_id": "sess_hist_replay", "title_hint": "补发留底验收"
            }),
            EventOrigin::StartupReplay,
        );
        let entries = st.history_entries();
        assert_eq!(entries.len(), 1, "启动补发的积压提醒同样是入账，一并留底");
        assert_eq!(entries[0].agent, "zcode");
    }

    #[test]
    fn history_entries_are_newest_first() {
        let (st, _audio_rx) = state();
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "s-hist-2", "title_hint": "留底顺序验收先"
            }),
            EventOrigin::Live,
        );
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-hist-3", "title_hint": "留底顺序验收后"
            }),
            EventOrigin::Live,
        );
        let entries = st.history_entries();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].title, "留底顺序验收后", "最新的排在最前");
        assert_eq!(entries[1].title, "留底顺序验收先");
    }

    // ---------------- 全屏聚焦遮罩（4.7） ----------------

    #[test]
    fn mask_upgrade_due_requires_every_condition() {
        let timeout = Duration::from_secs(5 * 60);
        // 已到时：按「武装于 5 分钟前」构造。
        let armed = Instant::now() - timeout;

        // 五个条件齐了才遮。
        assert!(mask_upgrade_due(true, 2, true, false, armed, timeout));
        // 出错档同样会遮。
        assert!(mask_upgrade_due(true, 3, true, false, armed, timeout));

        // 开关关着（含挂定时期间被关掉）不遮。
        assert!(!mask_upgrade_due(false, 2, true, false, armed, timeout));
        // 普通级别永远不遮屏。
        assert!(!mask_upgrade_due(true, 1, true, false, armed, timeout));
        // 已确认（不在待处理清单）不遮。
        assert!(!mask_upgrade_due(true, 2, false, false, armed, timeout));
        // 点遮罩空白退回过的不重试。
        assert!(!mask_upgrade_due(true, 2, true, true, armed, timeout));
        // 没到时不遮。
        assert!(!mask_upgrade_due(
            true,
            2,
            true,
            false,
            Instant::now(),
            timeout
        ));
    }

    #[test]
    fn mask_timer_checks_pending_backout_and_confirm() {
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().mask_enabled = true;
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-mask", "title_hint": "遮罩验收"
            }),
            EventOrigin::Live,
        );
        let rid = response["reminder_id"].as_str().unwrap().to_string();
        let timeout = Duration::from_secs(5 * 60);
        let armed = Instant::now() - timeout;

        // 提醒还在待处理清单里且已到时：该遮。
        assert!(st.mask_upgrade_due_for(&rid, armed, timeout));

        // 用户点遮罩空白退回：同一条不再自动重试。
        st.mask_backed_out.lock().unwrap().insert(rid.clone());
        assert!(!st.mask_upgrade_due_for(&rid, armed, timeout));

        // 确认之后到点的定时自然空转：清单里找不到了就不遮。
        st.mask_backed_out.lock().unwrap().clear();
        st.dismiss(&rid, "test:mask-confirm");
        assert!(!st.mask_upgrade_due_for(&rid, armed, timeout));

        // 开关关掉后到点同样不遮。
        st.handle_event(
            json!({
                "kind": "event", "agent": "zcode", "event": "needs_input",
                "session_id": "s-mask-2", "title_hint": "遮罩验收二"
            }),
            EventOrigin::Live,
        );
        let rid2 = st.pending_items()[0].id.clone();
        *st.mask_backed_out.lock().unwrap() = HashSet::new();
        st.settings.lock().unwrap().mask_enabled = false;
        assert!(
            !st.mask_upgrade_due_for(&rid2, armed, timeout),
            "开关关着不遮"
        );
    }

    #[test]
    fn mask_closes_when_confirmed_or_backed_out() {
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().mask_enabled = true;
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-mask-close", "title_hint": "遮罩收起验收"
            }),
            EventOrigin::Live,
        );
        let rid = response["reminder_id"].as_str().unwrap().to_string();

        // 单条确认（列表 ×、遮罩上的「知道了」都走 dismiss）：遮的正是在撤的
        // 这条时收起遮罩。
        *st.mask_shown.lock().unwrap() = Some(rid.clone());
        st.dismiss(&rid, "test:mask-dismiss");
        assert!(st.mask_shown.lock().unwrap().is_none(), "确认应收起遮罩");

        // 全部确认（卡片「知道了」、托盘菜单都走 ack_all）：遮着哪条都收。
        st.handle_event(
            json!({
                "kind": "event", "agent": "zcode", "event": "needs_input",
                "session_id": "s-mask-close-2", "title_hint": "遮罩收起验收二"
            }),
            EventOrigin::Live,
        );
        *st.mask_shown.lock().unwrap() = Some("another-id".into());
        st.ack_all("test:mask-ack-all");
        assert!(
            st.mask_shown.lock().unwrap().is_none(),
            "全部确认应收起遮罩"
        );

        // 点遮罩空白退回：收起并记录，这一条不再自动重试；提醒仍在清单里。
        let response2 = st.handle_event(
            json!({
                "kind": "event", "agent": "codex", "event": "needs_input",
                "session_id": "s-mask-close-3", "title_hint": "遮罩退回验收"
            }),
            EventOrigin::Live,
        );
        let rid3 = response2["reminder_id"].as_str().unwrap().to_string();
        *st.mask_shown.lock().unwrap() = Some(rid3.clone());
        let backed = st.mask_back_out();
        assert_eq!(backed.as_deref(), Some(rid3.as_str()));
        assert!(st.mask_shown.lock().unwrap().is_none());
        assert!(
            st.mask_backed_out.lock().unwrap().contains(&rid3),
            "退回过的应记录在案"
        );
        assert_eq!(st.pending(), 1, "退回不清待处理清单");
    }

    // ---------------- 提醒形式：系统通知（4.3） ----------------

    #[test]
    fn system_notification_form_keeps_intake_chain() {
        let (st, audio_rx) = state();
        st.settings.lock().unwrap().alert_style = AlertStyle::SystemNotification;
        assert!(
            st.uses_system_notification(),
            "选了系统通知后实时提醒改走系统通知"
        );
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-sysnotify", "title_hint": "系统通知验收"
            }),
            EventOrigin::Live,
        );
        // 只是展示形式不同：照常入待处理清单、写历史留底、出声提醒。
        assert_eq!(st.pending(), 1, "系统通知形式照常入清单计数");
        assert_eq!(st.history_entries().len(), 1, "系统通知形式照常留底");
        assert!(
            matches!(
                audio_rx.try_recv().unwrap(),
                AudioJob::Sound { level: 2, .. }
            ),
            "提示音不受形式选择影响"
        );
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Speak { .. }
        ));

        // 换回弹卡片：回到现状行为。
        st.settings.lock().unwrap().alert_style = AlertStyle::Card;
        assert!(!st.uses_system_notification());
    }

    #[test]
    fn system_notification_form_defaults_to_card() {
        let (st, _audio_rx) = state();
        assert!(!st.uses_system_notification(), "提醒形式默认弹卡片（现状）");
    }

    // ---------------- 忙碌阈值提醒（1.3 第 1 条） ----------------

    /// 任务时长计算：从开始信号到提醒发生，跨时区按同一时刻折算。
    #[test]
    fn turn_elapsed_secs_measures_across_timezones() {
        // 同一时区相隔 30 秒。
        assert_eq!(
            turn_elapsed_secs("2026-11-28T10:00:00+08:00", "2026-11-28T10:00:30+08:00"),
            Some(30)
        );
        // 写法不同但同一时刻（东八区 10:00 = 零区 02:00），仍算 30 秒。
        assert_eq!(
            turn_elapsed_secs("2026-11-28T10:00:00+08:00", "2026-11-28T02:00:30+00:00"),
            Some(30)
        );
        // 提醒早于开始信号（旧一轮的旧事）：返回 None，判定端按探不准处理。
        assert_eq!(
            turn_elapsed_secs("2026-11-28T10:00:30+08:00", "2026-11-28T10:00:00+08:00"),
            None
        );
        // 任一时间解析不了：返回 None。
        assert_eq!(
            turn_elapsed_secs("不是时间", "2026-11-28T10:00:30+08:00"),
            None
        );
        assert_eq!(turn_elapsed_secs("2026-11-28T10:00:00+08:00", ""), None);
    }

    /// 阈值判定：开关、轻级别、有信号、不足阈值四条缺一不可。
    #[test]
    fn small_task_skipped_needs_all_four_conditions() {
        // 开着 + 轻级别 + 跑了 10 秒（阈值 20）：跳过。
        assert!(small_task_skipped(true, 20, 1, Some(10)));
        // 恰好跑满阈值（含相等）算长任务：照常提醒。
        assert!(!small_task_skipped(true, 20, 1, Some(20)));
        assert!(!small_task_skipped(true, 20, 1, Some(21)));
        // 重要提醒（待确认/出错）永远不跳。
        assert!(!small_task_skipped(true, 20, 2, Some(0)));
        assert!(!small_task_skipped(true, 20, 3, Some(0)));
        // 没有开始信号照常提醒：宁可多提醒也不误吞。
        assert!(!small_task_skipped(true, 20, 1, None));
        // 开关关着一律不跳。
        assert!(!small_task_skipped(false, 20, 1, Some(1)));
        // 换档生效：60 秒档下 30 秒的小任务也跳。
        assert!(small_task_skipped(true, 60, 1, Some(30)));
        assert!(!small_task_skipped(true, 10, 1, Some(30)));
    }

    /// 集成：开始信号 10 秒前的会话来了完成提醒（阈值 20 秒）——整体跳过：
    /// 不弹卡、不出声、不计待处理、不算会话新动态，但历史留底照写。
    #[test]
    fn small_task_below_threshold_is_skipped_but_recorded() {
        let (st, audio_rx) = state();
        st.settings.lock().unwrap().small_task_skip = true;
        let session = format!("smalltask-{}", uuid::Uuid::new_v4());
        let hint_path = write_session_hint_ago(&session, 10);
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": session, "title_hint": "小任务验收"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["accepted"], json!(false));
        assert_eq!(response["reason"], json!("small_task"));
        assert!(st.current_summary().is_null(), "不弹卡（无当前卡片）");
        assert_eq!(st.pending(), 0, "不计待处理");
        assert!(
            matches!(audio_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "不出声"
        );
        assert_eq!(st.history_entries().len(), 1, "历史留底照写，翻旧账完整");
        assert!(
            !st.session_seq
                .lock()
                .unwrap()
                .contains_key(&format!("workbuddy|{session}")),
            "被跳过的小任务不算会话新动态，不停重呼"
        );
        let _ = std::fs::remove_file(hint_path);
    }

    /// 集成：同样不足阈值，但重要提醒（待确认）与探不到开始信号的会话
    /// 都照常提醒——宁可多提醒也不误吞。
    #[test]
    fn small_task_spares_important_and_signalless_reminders() {
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().small_task_skip = true;
        // 有开始信号（10 秒前）的待确认：阈值不影响重要提醒。
        let session = format!("smalltask-{}", uuid::Uuid::new_v4());
        let hint_path = write_session_hint_ago(&session, 10);
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": session, "title_hint": "小任务重要验收"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["accepted"], json!(true));
        assert_eq!(st.pending(), 1);
        let _ = std::fs::remove_file(hint_path);

        // 没有任何开始信号的完成提醒：照常弹卡。
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "smalltask-no-hint", "title_hint": "小任务无信号验收"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["accepted"], json!(true));
        assert!(!st.current_summary().is_null());
    }

    /// 集成：任务时长达到阈值（开始信号 25 秒前、阈值 20 秒）照常提醒。
    #[test]
    fn small_task_at_or_above_threshold_still_alerts() {
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().small_task_skip = true;
        let session = format!("smalltask-{}", uuid::Uuid::new_v4());
        let hint_path = write_session_hint_ago(&session, 25);
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": session, "title_hint": "长任务验收"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["accepted"], json!(true), "跑满阈值算长任务");
        assert!(!st.current_summary().is_null());
        let _ = std::fs::remove_file(hint_path);
    }

    // ---------------- 回到对话自动清卡（1.3 第 3 条） ----------------

    /// 「回到对话」触发判定：上次为 None 只记基线；时间严格变大才算新指令；
    /// 变小、相等、解析不了都不动作。
    #[test]
    fn prompt_arrived_only_on_strictly_newer_timestamp() {
        assert!(
            !prompt_arrived(None, "2026-11-28T10:00:00+08:00"),
            "首次见到只记基线"
        );
        assert!(prompt_arrived(
            Some("2026-11-28T10:00:00+08:00"),
            "2026-11-28T10:00:01+08:00"
        ));
        assert!(!prompt_arrived(
            Some("2026-11-28T10:00:01+08:00"),
            "2026-11-28T10:00:00+08:00"
        ));
        assert!(!prompt_arrived(
            Some("2026-11-28T10:00:00+08:00"),
            "2026-11-28T10:00:00+08:00"
        ));
        assert!(!prompt_arrived(Some("坏数据"), "2026-11-28T10:00:00+08:00"));
        assert!(!prompt_arrived(Some("2026-11-28T10:00:00+08:00"), "坏数据"));
    }

    /// 清卡：只清目标会话的待处理，别的会话不动；开关关着整体不动作；
    /// 正在展示的对应卡片收起、遮着的对应条收起遮罩；历史留底一条不删。
    #[test]
    fn clear_for_session_targets_only_that_session() {
        let (st, _audio_rx) = state();
        // 开关默认关：清卡调用是空操作。
        st.handle_event(
            needs_input_event("workbuddy", "s-keep-1", "清卡验收关"),
            EventOrigin::Live,
        );
        st.clear_for_session("s-keep-1");
        assert_eq!(st.pending(), 1, "开关关着不清卡");

        st.settings.lock().unwrap().back_to_chat_clear = true;
        // 再挂两条：另一会话的待确认 + 目标会话的待确认（后者同时在屏上且被遮罩遮着）。
        st.handle_event(
            needs_input_event("zcode", "s-keep-2", "清卡验收别动"),
            EventOrigin::Live,
        );
        let response = st.handle_event(
            needs_input_event("workbuddy", "s-clear", "清卡验收目标"),
            EventOrigin::Live,
        );
        let target_id = response["reminder_id"].as_str().unwrap().to_string();
        assert_eq!(st.pending(), 3);
        *st.mask_shown.lock().unwrap() = Some(target_id.clone());

        st.clear_for_session("s-clear");

        assert_eq!(st.pending(), 2, "只清目标会话");
        assert!(
            st.pending_items().iter().all(|r| r.session_id != "s-clear"),
            "目标会话的待处理清空"
        );
        assert!(
            st.mask_shown.lock().unwrap().is_none(),
            "遮着的对应条收起遮罩"
        );
        assert!(st.current_summary().is_null(), "正在展示的对应卡片收起");
        // 历史留底一条不删（三条入账记录都还在）。
        assert_eq!(st.history_entries().len(), 3, "清卡不动历史留底");
    }

    /// 清卡后卡片仍在（current 属别的会话）时不动展示视图；
    /// 轮询只在会话的指令时刻更新后才触发清卡，首轮扫描只记基线。
    #[test]
    fn back_to_chat_poll_baselines_first_then_clears_on_new_prompt() {
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().back_to_chat_clear = true;
        let dir =
            std::env::temp_dir().join(format!("agentbell-backtochat-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let t1 = iso_secs_ago(0);
        write_session_hint_in(&dir, "poll-s1", &t1);
        st.handle_event(
            needs_input_event("workbuddy", "poll-s1", "轮询清卡验收"),
            EventOrigin::Live,
        );
        assert_eq!(st.pending(), 1);

        // 第一轮：首次见到这个会话，只记基线，不清卡。
        st.poll_back_to_chat_from(&dir);
        assert_eq!(st.pending(), 1, "首轮扫描只记基线");

        // 用户在会话里发了新指令（线索时间变新）：清卡。
        write_session_hint_in(&dir, "poll-s1", &iso_secs_ago(-1));
        st.poll_back_to_chat_from(&dir);
        assert_eq!(st.pending(), 0, "新指令到达后清掉该会话的待处理");
        assert_eq!(st.history_entries().len(), 1, "历史留底保留");

        // 别的会话发新指令，不影响已清空的会话，也不误清其它会话的卡。
        st.handle_event(
            needs_input_event("zcode", "poll-s2", "轮询清卡验收二"),
            EventOrigin::Live,
        );
        write_session_hint_in(&dir, "poll-s1", &iso_secs_ago(-2));
        st.poll_back_to_chat_from(&dir);
        assert_eq!(
            st.pending(),
            1,
            "同一会话连续新指令不重复清、别会话不受影响"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 构造一条待确认事件的负载（多条测试共用）。
    fn needs_input_event(agent: &str, session: &str, title: &str) -> Value {
        json!({
            "kind": "event", "agent": agent, "event": "needs_input",
            "session_id": session, "title_hint": title
        })
    }

    /// 当前时间往前 `ago_secs` 秒的 RFC3339 时间串（`ago_secs` 为负即未来）。
    fn iso_secs_ago(ago_secs: i64) -> String {
        (chrono::Local::now() - chrono::Duration::seconds(ago_secs))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, false)
    }

    /// 往真实会话线索目录写一份「N 秒前发过指令」的线索文件（忙碌阈值集成
    /// 测试的开始信号），返回文件路径供测完清理。会话标识含 uuid，不与真实
    /// 会话撞名。
    fn write_session_hint_ago(session: &str, ago_secs: i64) -> PathBuf {
        let dir = agentbell_core::paths::sessions_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{session}.json"));
        std::fs::write(
            &path,
            serde_json::json!({
                "session_id": session,
                "title": "阈值验收",
                "cwd": "E:/work/demo",
                "updated_at": iso_secs_ago(ago_secs)
            })
            .to_string(),
        )
        .unwrap();
        path
    }

    /// 往指定目录写一份线索文件（回到对话清卡的轮询测试用临时目录）。
    fn write_session_hint_in(dir: &std::path::Path, session: &str, updated_at: &str) {
        std::fs::write(
            dir.join(format!("{session}.json")),
            serde_json::json!({
                "session_id": session,
                "title": "轮询验收",
                "cwd": "E:/work/demo",
                "updated_at": updated_at
            })
            .to_string(),
        )
        .unwrap();
    }

    // ---------------- 自动识别终端窗口（1.3 组 1 第 4 条） ----------------

    /// 落点只剩目录档的助手（终端里跑的），开着识别时按钮文案按可达的最高档
    /// 「打开窗口」表述；设置关掉后维持目录档的现状文案。
    #[test]
    fn directory_tier_becomes_window_tier_when_terminal_detection_on() {
        let (st, _rx) = state();
        st.handle_event(
            json!({
                "kind": "event", "agent": "claudecode", "event": "needs_input",
                "session_id": "term-s1", "title_hint": "终端里的会话",
                "cwd": "E:/work/demo"
            }),
            EventOrigin::Live,
        );
        let reminder = st.pending.lock().unwrap().last().unwrap().clone();
        assert_eq!(reminder.handoff, "app", "识别开着：目录档升级为窗口档");

        st.settings.lock().unwrap().auto_detect_terminal = false;
        st.handle_event(
            json!({
                "kind": "event", "agent": "claudecode", "event": "needs_input",
                "session_id": "term-s2", "title_hint": "终端里的会话二",
                "cwd": "E:/work/demo"
            }),
            EventOrigin::Live,
        );
        let reminder = st.pending.lock().unwrap().last().unwrap().clone();
        assert_eq!(reminder.handoff, "directory", "识别关掉：维持目录档现状");

        // 会话跑在自家图形窗口里的助手不做终端识别，目录档文案不变。
        st.settings.lock().unwrap().auto_detect_terminal = true;
        st.handle_event(
            json!({
                "kind": "event", "agent": "qodercn", "event": "needs_input",
                "session_id": "adhoc-qodercn-1", "title_hint": "图形窗口的会话",
                "cwd": "E:/work/demo"
            }),
            EventOrigin::Live,
        );
        let reminder = st.pending.lock().unwrap().last().unwrap().clone();
        assert_eq!(
            reminder.handoff, "directory",
            "图形宿主的助手不参与终端识别"
        );
    }

    /// 会话→窗口的记忆表：存取、按键区分会话，跟着 AppState 建好即空。
    #[test]
    fn terminal_window_memory_stores_per_session() {
        let (st, _rx) = state();
        assert!(st.terminal_windows.lock().unwrap().is_empty());
        st.terminal_windows.lock().unwrap().insert(
            "claudecode|term-s1".into(),
            TerminalWindowMemory {
                hwnd: 12345,
                process: r"c:\windows\system32\cmd.exe".into(),
            },
        );
        let memory = st
            .terminal_windows
            .lock()
            .unwrap()
            .get("claudecode|term-s1")
            .cloned()
            .expect("应取回记忆");
        assert_eq!(memory.hwnd, 12345);
        // 别的会话不受影响。
        assert!(st
            .terminal_windows
            .lock()
            .unwrap()
            .get("claudecode|term-s2")
            .is_none());
    }

    // ---------------- 「知道了」二次确认与点击卡片动作（本次任务 1/2） ----------------

    /// 弹一条待确认提醒进待处理清单，返回提醒 id（点击动作相关测试共用）。
    fn push_needs_input(st: &AppState, session: &str) -> String {
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": session, "title_hint": "点击动作验收"
            }),
            EventOrigin::Live,
        );
        response["reminder_id"].as_str().unwrap().to_string()
    }

    /// 「知道了」二次确认的窗口判定纯逻辑：窗口边界与开关关着的现状口径。
    #[test]
    fn ack_click_window_pure_logic() {
        let now = Instant::now();
        // 开关关着（默认）不走二次确认窗口：命令端直接确认清卡。
        assert!(!ack_click_confirms(false, Some(now), now));
        assert!(!ack_click_confirms(false, None, now));
        // 开关开着：没武装过不算生效；武装后窗口内生效。
        assert!(!ack_click_confirms(true, None, now), "没有确认态时不生效");
        assert!(
            ack_click_confirms(true, Some(now - Duration::from_millis(1999)), now),
            "窗口内（差 1 毫秒满 2 秒）第二次点击生效"
        );
        // 窗口外（含整 2 秒边界）不算生效：由下一次点击重新武装。
        assert!(
            !ack_click_confirms(true, Some(now - Duration::from_secs(2)), now),
            "整 2 秒边界已超窗"
        );
        assert!(!ack_click_confirms(
            true,
            Some(now - Duration::from_secs(3)),
            now
        ));
    }

    #[test]
    fn ack_click_off_clears_immediately_like_before() {
        let (st, _audio_rx) = state();
        assert!(!st.settings.lock().unwrap().ack_double_click);
        push_needs_input(&st, "s-ack-off");
        assert_eq!(st.pending(), 1);
        // 默认关：一次点击直接清卡，与原有「知道了」完全一致。
        st.ack_click();
        assert_eq!(st.pending(), 0, "开关关着应一次点击即确认");
        assert!(st.current_summary().is_null());
    }

    #[test]
    fn ack_click_double_needs_second_click_within_window() {
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().ack_double_click = true;
        push_needs_input(&st, "s-ack-double");
        assert_eq!(st.pending(), 1);
        // 第一次点击：进入确认态，不清卡。
        st.ack_click();
        assert_eq!(st.pending(), 1, "第一次点击只进确认态");
        assert!(st.ack_armed_at.lock().unwrap().is_some(), "确认态应已武装");
        // 2 秒窗口内第二次点击：确认清卡，确认态随之清掉。
        st.ack_click();
        assert_eq!(st.pending(), 0, "窗口内第二次点击应确认");
        assert!(st.ack_armed_at.lock().unwrap().is_none());
    }

    #[test]
    fn ack_click_after_window_rearms_without_confirming() {
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().ack_double_click = true;
        push_needs_input(&st, "s-ack-timeout");
        // 把武装时刻老化到 3 秒前，模拟「确认态已超时自动还原」。
        *st.ack_armed_at.lock().unwrap() = Some(Instant::now() - Duration::from_secs(3));
        // 超时后的点击算第一次：重新武装，不清卡。
        st.ack_click();
        assert_eq!(st.pending(), 1, "超时后的点击算第一次，不清卡");
        assert!(st.ack_armed_at.lock().unwrap().is_some(), "应重新武装");
        // 重新武装后的窗口内第二次点击照常生效。
        st.ack_click();
        assert_eq!(st.pending(), 0);
    }

    /// 切换展示视图时确认态复位：旧卡片的确认窗口不串到新卡片上。
    #[test]
    fn reset_ack_arm_clears_state_and_invalidates_timer() {
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().ack_double_click = true;
        push_needs_input(&st, "s-ack-reset");
        st.ack_click();
        assert!(st.ack_armed_at.lock().unwrap().is_some());
        let epoch = *st.ack_arm_epoch.lock().unwrap();
        // 新卡片上屏：确认态清空、代数 +1（旧还原定时到点自然作废）。
        st.reset_ack_arm();
        assert!(st.ack_armed_at.lock().unwrap().is_none());
        assert_eq!(*st.ack_arm_epoch.lock().unwrap(), epoch + 1);
    }

    /// 点击卡片空白处的「确认掉」档：与「知道了」一致清卡（清卡不代替任何
    /// 真实确认），且不吃「知道了」按钮的二次确认——空白点击是整卡范围的
    /// 明确操作，一次点击即生效。
    #[test]
    fn card_blank_click_ack_mode_clears_ignoring_double_click() {
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().ack_double_click = true;
        st.settings.lock().unwrap().card_click_action = CardClickAction::Ack;
        let id = push_needs_input(&st, "s-blank-ack");
        assert_eq!(st.pending(), 1);
        crate::win::card_blank_click_inner(&st, Some(id));
        assert_eq!(st.pending(), 0, "「确认掉」应与「知道了」一致清卡");
        assert!(st.current_summary().is_null());
    }

    /// 默认档「打开对话」：解析不出落点的提醒（无深链、无项目目录）点击
    /// 不动作也不清卡——点了没反应好过把用户送错地方。
    #[test]
    fn card_blank_click_session_mode_without_target_does_not_clear() {
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().card_click_action = CardClickAction::Session;
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "claudecode", "event": "needs_input",
                "session_id": "no-target-session"
            }),
            EventOrigin::Live,
        );
        let id = response["reminder_id"].as_str().unwrap().to_string();
        assert_eq!(st.pending(), 1);
        crate::win::card_blank_click_inner(&st, Some(id));
        assert_eq!(st.pending(), 1, "解析不出落点时不动作也不清卡");
        assert!(st.current_summary().is_object(), "卡片保持原样");
    }

    /// 「打开项目」档：没有项目可开（无工作区、无目录）时退回「打开对话」
    /// 的默认落点，同样解析不出就不清卡。
    #[test]
    fn card_blank_click_workspace_mode_without_project_falls_back() {
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().card_click_action = CardClickAction::Workspace;
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "claudecode", "event": "needs_input",
                "session_id": "no-project-session"
            }),
            EventOrigin::Live,
        );
        let id = response["reminder_id"].as_str().unwrap().to_string();
        assert_eq!(st.pending(), 1);
        crate::win::card_blank_click_inner(&st, Some(id));
        assert_eq!(st.pending(), 1, "退回打开对话且解析不出落点时不清卡");
    }

    // ---------------- 历史保留与脱敏（本次任务 1/2） ----------------

    /// 每日清理门槛纯逻辑：今天清过就不再清，换了日期才清。
    #[test]
    fn daily_history_prune_runs_once_per_day() {
        let today = chrono::Local::now().date_naive();
        let yesterday = today - chrono::Duration::days(1);
        assert!(AppState::needs_daily_prune(None, today), "没清过要清");
        assert!(
            AppState::needs_daily_prune(Some(yesterday), today),
            "昨天清过今天还要清"
        );
        assert!(
            !AppState::needs_daily_prune(Some(today), today),
            "今天清过就不重复清"
        );
    }

    /// 「保留提醒历史」开关关掉：提醒照常入账（弹卡、计数）但不再写留底，
    /// 已有留底文件保持原样。
    #[test]
    fn history_keep_off_stops_appending_but_reminders_flow() {
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().history_keep = false;
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "keep-off-session"
            }),
            EventOrigin::Live,
        );
        assert_eq!(st.pending(), 1, "提醒本身照常入账");
        assert_eq!(st.history_entries().len(), 0, "开关关掉后不再新增留底");
    }

    /// 默认（开关开、说明完整）：留底行为与现状一致，说明原样入库。
    #[test]
    fn history_defaults_keep_full_message() {
        let (st, _audio_rx) = state();
        assert!(st.settings.lock().unwrap().history_keep);
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "full-msg-session",
                "message": "完成说明原文"
            }),
            EventOrigin::Live,
        );
        let entries = st.history_entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].message, "完成说明原文", "默认完整留底说明");
    }

    /// 留底说明截断（本次任务 2）：收紧档只影响留底文件里的说明，
    /// 卡片与语音用的内存提醒保持原文。
    #[test]
    fn history_message_truncate_only_affects_stored_copy() {
        let (st, _audio_rx) = state();
        let long_message = "字".repeat(300);
        st.settings.lock().unwrap().history_message_truncate =
            crate::settings::HistoryMessageTruncate::Chars100;
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "trunc-session",
                "message": long_message
            }),
            EventOrigin::Live,
        );

        // 留底文件里只剩前 100 字。
        let entries = st.history_entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0].message.chars().count(),
            100,
            "留底说明截到 100 字"
        );
        // 卡片与语音用的内存提醒沿用入账时的展示上限（说明进卡片前本就截到
        // 200 字），不受留底截断档影响。
        let shown = st.current.lock().unwrap().clone().unwrap();
        assert_eq!(
            shown.message.chars().count(),
            200,
            "卡片展示保持入账时的 200 字上限，不受留底截断影响"
        );

        // 只留类型档：说明清空，但提醒类型仍在记录里。
        st.settings.lock().unwrap().history_message_truncate =
            crate::settings::HistoryMessageTruncate::TypeOnly;
        st.handle_event(
            json!({
                "kind": "event", "agent": "zcode", "event": "completed",
                "session_id": "type-only-session",
                "message": "只留类型验收"
            }),
            EventOrigin::Live,
        );
        let entries = st.history_entries();
        assert_eq!(entries[0].message, "", "只留类型档说明清空");
        assert_eq!(entries[0].event, "completed", "提醒类型仍保留在记录里");
    }

    /// 每天首次入账触发一次保留天数清理：过期条目按发生时间清掉，
    /// 同一天第二次入账不再重复清。
    #[test]
    fn first_daily_append_prunes_expired_entries() {
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().history_keep_days = 3;
        // 手工造一条 10 天前的过期留底与一条新鲜的。
        let now = chrono::Local::now();
        let old = crate::state::Reminder {
            id: "expired-old".into(),
            agent: "workbuddy".into(),
            agent_name: "WorkBuddy".into(),
            event: "completed".into(),
            event_label: "已完成".into(),
            level: 1,
            title: "过期留底".into(),
            project: String::new(),
            session_id: "old-session".into(),
            session_short: "old".into(),
            cwd: String::new(),
            handoff: String::new(),
            message: String::new(),
            occurred_at: (now - chrono::Duration::days(10))
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
            duplicates: 1,
            transient: false,
            tool_confirm: None,
            privacy_masked: None,
        };
        {
            let path = st.history_file.lock().unwrap().clone();
            crate::history::append_to(&path, &old);
        }
        assert_eq!(st.history_entries().len(), 1);

        // 今天首次入账：清理跟落底同一次发生，过期条目消失。
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "prune-daily-session"
            }),
            EventOrigin::Live,
        );
        let entries = st.history_entries();
        assert_eq!(entries.len(), 1, "过期条目被清理，只剩当天入账这条");
        assert_ne!(entries[0].id, "expired-old");
        assert_eq!(
            *st.history_pruned_day.lock().unwrap(),
            Some(chrono::Local::now().date_naive()),
            "清理日期已记下"
        );
    }

    /// 「保留提醒历史」开关关掉时不跑清理：已有留底文件里的过期条目也保持
    /// 原样（不主动清空，用户手动删）。
    #[test]
    fn history_keep_off_skips_prune_too() {
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().history_keep = false;
        // 模拟「昨天已清过」之外的另一种情况：从没清过，今天首次入账。
        assert_eq!(*st.history_pruned_day.lock().unwrap(), None);
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "keep-off-no-prune"
            }),
            EventOrigin::Live,
        );
        // 开关关着：没清也不落底，清理日期不会被记成今天（下次开开关当天
        // 首次入账仍会清一次）。
        assert_eq!(*st.history_pruned_day.lock().unwrap(), None);
        assert_eq!(st.history_entries().len(), 0);
    }

    // ---------------- 全局快捷键（本批） ----------------

    /// 默认全不绑定时：同步是无动作，状态查询三个动作都未注册；
    /// 界面句柄还没就位（测试环境没有 AppHandle）时同步直接放弃，不报错。
    /// 开着开关选了键位但注册表里没有该动作 → 状态标注占用成立。
    #[test]
    fn hotkey_sync_and_status_default_to_nothing_bound() {
        use std::str::FromStr as _;
        let (st, _audio_rx) = state();

        // 默认设置：同步是无动作，句柄缺失也不报错。
        st.sync_hotkeys();
        let status = st.hotkey_status();
        for action in HotkeyAction::ALL {
            assert_eq!(
                status[action.key()],
                json!(false),
                "{} 默认未注册",
                action.key()
            );
        }

        // 开着开关选了键位（句柄缺失挂不上）：状态仍是未注册，
        // 设置页据此标注「键位被占用，换个组合」的判定条件成立。
        st.settings.lock().unwrap().hotkey_open_list = crate::settings::HotkeyBinding {
            enabled: true,
            combo: crate::settings::HotkeyCombo::CtrlAltB,
        };
        st.sync_hotkeys();
        assert_eq!(st.hotkey_status()["open_list"], json!(false));

        // 分发只认已登记的键位：未注册的键位按下去是无动作，不报错。
        let alien = Shortcut::from_str("ctrl+alt+b").expect("测试键位应能解析");
        st.dispatch_hotkey(alien);
    }

    // ---------------- 第 1 波四项：类型开关 / 项目屏蔽 / 知道了范围 / 压制行为 ----------------

    /// 任务完成与普通通报的类型开关关掉时，对应事件在入账最前面就滤掉——
    /// 不弹卡、不出声、不计数、不留底；重新打开后照常提醒（开关即时生效）。
    #[test]
    fn type_switches_suppress_completed_and_notify_at_intake() {
        let (st, audio_rx) = state();
        st.settings.lock().unwrap().notify_completed = false;

        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "s-type-done", "title_hint": "完成开关验收",
                "message": "这一轮任务完成了，内容足够长以形成指纹。"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["suppressed"], json!(true));
        assert_eq!(response["reason"], json!("completed_alerts_disabled"));
        assert!(st.current_summary().is_null(), "关掉的类型不弹卡");
        assert_eq!(st.pending(), 0, "关掉的类型不计数");
        assert!(
            matches!(audio_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "关掉的类型不出声不念话"
        );
        assert_eq!(st.history_entries().len(), 0, "未入账也就不留底");

        // 普通通报开关同样独立生效。
        st.settings.lock().unwrap().notify_notify = false;
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "notify",
                "session_id": "s-type-note", "title_hint": "通报开关验收"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["reason"], json!("notify_alerts_disabled"));
        assert_eq!(st.history_entries().len(), 0);

        // 重新打开后照常提醒（开关即时生效）。
        st.settings.lock().unwrap().notify_completed = true;
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "s-type-done2", "title_hint": "完成开关恢复验收",
                "message": "重新打开后这一轮任务完成，照常提醒。"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["accepted"], json!(true));
        assert!(!st.current_summary().is_null());
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound { level: 1, .. }
        ));
    }

    /// 两个类型开关都关时：待确认保持常开、配额用量告警（usage）照常入账——
    /// 类型开关不误伤这两类提醒；设置页的测试提醒不走入账（emit_test 直接
    /// 构造提醒），同样不受影响。
    #[test]
    fn type_switches_spare_usage_and_needs_input() {
        let (st, audio_rx) = state();
        st.settings.lock().unwrap().notify_completed = false;
        st.settings.lock().unwrap().notify_notify = false;

        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "usage",
                "session_id": "s-type-usage", "title_hint": "用量告警不误伤"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["accepted"], json!(true));
        assert!(!st.current_summary().is_null(), "配额告警照常弹卡");
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound { level: 1, .. }
        ));
        // 配额告警的语音任务也取走，后面只看待确认的声音任务。
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Speak { .. }
        ));

        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-type-input", "title_hint": "待确认不误伤"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["accepted"], json!(true));
        assert_eq!(st.pending(), 1, "待确认保持常开，照常计数");
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound { level: 2, .. }
        ));
    }

    /// 项目屏蔽在入账最前面就滤掉清单里项目的全部提醒：目录写法不同
    /// （大小写、斜杠方向、尾斜杠）也算同一个目录；其他项目照常提醒。
    #[test]
    fn muted_project_suppresses_at_intake_with_normalized_path() {
        let (st, audio_rx) = state();
        st.settings.lock().unwrap().muted_projects = vec![r#"E:\ProjA\"#.to_string()];

        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-proj-muted", "title_hint": "项目屏蔽验收",
                "cwd": "e:/projA"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["suppressed"], json!(true));
        assert_eq!(response["reason"], json!("project_muted"));
        assert!(st.current_summary().is_null(), "屏蔽的项目不弹卡");
        assert_eq!(st.pending(), 0, "屏蔽的项目不计数");
        assert!(
            matches!(audio_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "屏蔽的项目不出声不念话"
        );
        assert_eq!(st.history_entries().len(), 0, "未入账也就不留底");

        // 其他项目照常提醒。
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-proj-other", "title_hint": "项目屏蔽对照",
                "cwd": r"D:\proj-b"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["accepted"], json!(true));
        assert_eq!(st.pending(), 1);
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound { level: 2, .. }
        ));

        // 取消屏蔽后（清单即时生效）同一目录照常提醒。
        st.ack_all("test:clear-project");
        st.settings.lock().unwrap().muted_projects.clear();
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-proj-restored", "title_hint": "项目屏蔽恢复",
                "cwd": r"E:\proj-a"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["accepted"], json!(true));
        assert_eq!(st.pending(), 1);
    }

    /// 没有工作目录的提醒（配额用量告警等内部通报）不受项目屏蔽影响：
    /// 没有目录可比对，宁可照常提醒也不误吞。
    #[test]
    fn muted_project_spares_reminders_without_cwd() {
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().muted_projects = vec![r"E:\proj-a".to_string()];

        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "usage",
                "session_id": "s-proj-nocwd", "title_hint": "无目录告警不误伤"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["accepted"], json!(true));
        assert!(!st.current_summary().is_null(), "无目录的提醒照常弹卡");
    }

    /// 按关键词屏蔽（第 6 波）在入账最前面就滤掉标题或说明里带屏蔽词的提醒：
    /// 不弹卡、不出声、不计数、不留底，只记运行流水账；不区分大小写；
    /// 不含屏蔽词的提醒照常提醒。
    #[test]
    fn muted_keyword_suppresses_at_intake_by_title_or_message() {
        let (st, audio_rx) = state();
        st.settings.lock().unwrap().muted_keywords =
            vec!["巡检报告".to_string(), "deploy check".to_string()];

        // 标题命中：整条跳过。
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-kw-title", "title_hint": "定时巡检报告：一切正常"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["suppressed"], json!(true));
        assert_eq!(response["reason"], json!("keyword_muted"));
        assert!(st.current_summary().is_null(), "命中的提醒不弹卡");
        assert_eq!(st.pending(), 0, "命中的提醒不计数");
        assert!(
            matches!(audio_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "命中的提醒不出声不念话"
        );
        assert_eq!(st.history_entries().len(), 0, "未入账也就不留底");

        // 说明命中（标题不带词）同样跳过；英文屏蔽词不区分大小写。
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "s-kw-message", "title_hint": "任务完成",
                "message": "已执行 Deploy Check，结果正常"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["suppressed"], json!(true));
        assert_eq!(response["reason"], json!("keyword_muted"));

        // 不含屏蔽词的提醒照常提醒。
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-kw-clean", "title_hint": "正常验收",
                "message": "需要人工确认部署方案"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["accepted"], json!(true));
        assert_eq!(st.pending(), 1);
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound { level: 2, .. }
        ));
    }

    /// 关键词清单为空（默认）或只剩清洗不掉的空词条目时什么都不屏蔽：
    /// 空串绝不当作屏蔽词，防止误填多余逗号把全部提醒都吞掉。
    #[test]
    fn muted_keyword_empty_list_blocks_nothing() {
        let (st, _audio_rx) = state();
        // 默认空清单：带词的提醒照常入账。
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-kw-empty", "title_hint": "默认清单不误伤"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["accepted"], json!(true));
        assert!(!st.current_summary().is_null(), "空清单照常弹卡");

        // 清单里混进空词条目（旁路写入未清洗的数据）时也不屏蔽一切。
        let mut st2_settings = st.settings.lock().unwrap();
        st2_settings.muted_keywords =
            vec![String::new(), "   ".to_string(), "唯一真实词".to_string()];
        drop(st2_settings);
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-kw-blank", "title_hint": "空词条目不误伤"
            }),
            EventOrigin::Live,
        );
        assert_eq!(
            response["accepted"],
            json!(true),
            "空词条目不该屏蔽一切提醒"
        );
    }

    /// 「知道了范围 = 仅当前条」时，点卡片「知道了」只撤下正在展示的这一条，
    /// 其余待处理留在清单里；对照默认档（清空全部）一次清完。
    #[test]
    fn ack_scope_current_only_dismisses_shown_card() {
        let (st, _audio_rx) = state();

        // 两条待确认（不同会话）：第二条同级不压制，照常顶上屏。
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-ack-a", "title_hint": "知道了范围甲"
            }),
            EventOrigin::Live,
        );
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-ack-b", "title_hint": "知道了范围乙"
            }),
            EventOrigin::Live,
        );
        assert_eq!(st.pending(), 2);
        let shown = st
            .current_summary()
            .get("id")
            .and_then(|v| v.as_str())
            .expect("第二条应正在展示")
            .to_string();

        // 仅当前条：点「知道了」只撤正在展示的这一条，另一条留在清单。
        st.settings.lock().unwrap().ack_scope = crate::settings::AckScope::Current;
        st.ack_click();
        assert_eq!(st.pending(), 1, "其余待处理留在清单里");
        let remaining = st
            .pending_items()
            .first()
            .map(|r| r.id.clone())
            .expect("剩下的应是没被展示的那条");
        assert_ne!(remaining, shown);
        assert!(st.current_summary().is_null(), "当前卡片已撤下");

        // 对照默认档（清空全部）：一次把清单清完。
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-ack-c", "title_hint": "知道了范围丙"
            }),
            EventOrigin::Live,
        );
        st.settings.lock().unwrap().ack_scope = crate::settings::AckScope::All;
        st.ack_click();
        assert_eq!(st.pending(), 0, "默认档一次清空全部（现状行为）");
    }

    /// 仅当前条档下没有正在展示的卡片时（无「当前条」可确认），按清空全部
    /// 处理，不出错。
    #[test]
    fn ack_scope_current_without_shown_card_clears_all() {
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().ack_scope = crate::settings::AckScope::Current;
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-ack-none", "title_hint": "无卡片时的确认"
            }),
            EventOrigin::Live,
        );
        assert_eq!(st.pending(), 1);
        // 先撤掉正在展示的卡片（current 变 None），再点「知道了」。
        let shown = st
            .current_summary()
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap()
            .to_string();
        st.dismiss(&shown, "test:hide-first");
        st.ack_click();
        assert_eq!(st.pending(), 0, "无当前条时退回清空全部");
    }

    #[test]
    fn ack_click_for_id_targets_selected_reminder_without_wiping_others() {
        let (st, _audio_rx) = state();
        st.settings.lock().unwrap().ack_scope = crate::settings::AckScope::Current;
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-id-a", "title_hint": "target-a"
            }),
            EventOrigin::Live,
        );
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-id-b", "title_hint": "target-b"
            }),
            EventOrigin::Live,
        );
        let items = st.pending_items();
        assert_eq!(items.len(), 2);
        let first_id = items[0].id.clone();
        let second_id = items[1].id.clone();
        assert_eq!(
            st.current_summary().get("id").and_then(|v| v.as_str()),
            Some(second_id.as_str())
        );

        st.ack_click_for_id(Some(&first_id));
        let left = st.pending_items();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, second_id);

        // Even when current is None, explicit id must dismiss only that item.
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-id-c", "title_hint": "target-c"
            }),
            EventOrigin::Live,
        );
        *st.current.lock().unwrap() = None;
        let items2 = st.pending_items();
        assert_eq!(items2.len(), 2);
        let pick_id = items2[0].id.clone();
        let keep_id = items2[1].id.clone();
        st.ack_click_for_id(Some(&pick_id));
        let left2 = st.pending_items();
        assert_eq!(left2.len(), 1);
        assert_eq!(left2[0].id, keep_id);
    }

    /// 压制行为纯逻辑：默认静音压住（现状）、照常出声、新卡顶上，三档的
    /// （照常出声, 新提醒顶上屏）两个开关各归各位。
    #[test]
    fn suppressed_alert_handling_pure_logic() {
        use crate::settings::SuppressedAlertBehavior as B;
        assert_eq!(
            suppressed_alert_handling(B::KeepSilent),
            (false, false),
            "默认：原卡保留、静音"
        );
        assert_eq!(
            suppressed_alert_handling(B::KeepSound),
            (true, false),
            "照常出声：原卡保留、声音放"
        );
        assert_eq!(
            suppressed_alert_handling(B::Replace),
            (false, true),
            "新卡顶上：不保留原卡展示"
        );
    }

    /// 默认档（静音压住）与改造前完全一致：挂待确认时来了任务完成，
    /// 完成卡被压住——原卡不动、无声音、不入待处理。
    #[test]
    fn suppressed_alert_silent_by_default_like_before() {
        let (st, audio_rx) = state();
        assert_eq!(
            st.settings.lock().unwrap().suppressed_alert,
            crate::settings::SuppressedAlertBehavior::KeepSilent
        );
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-sup-a", "title_hint": "压制默认档占卡"
            }),
            EventOrigin::Live,
        );
        let _ = audio_rx.try_recv().unwrap(); // 占卡那条的提示音
        let _ = audio_rx.try_recv().unwrap(); // 占卡那条的语音

        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "s-sup-b", "title_hint": "压制默认档压住",
                "message": "另一会话任务完成，被重要卡压住时应无动静。"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["suppressed"], json!(true));
        assert_eq!(response["sound_played"], json!(false));
        assert!(!st.current_summary().is_null());
        assert_eq!(
            st.current_summary().get("id").and_then(|v| v.as_str()),
            st.pending_items().first().map(|r| r.id.as_str()),
            "屏上仍是占卡那条待确认"
        );
        assert_eq!(st.pending(), 1, "被压住的轻级别提醒不进待处理");
        assert!(
            matches!(audio_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "默认档完全静音"
        );
    }

    /// 「保留原卡但照常出声」档：挂待确认时来了任务完成——原卡不动、
    /// 完成提醒的提示音与语音照常放；轻级别提醒不进待处理。
    #[test]
    fn suppressed_alert_keep_sound_plays_but_keeps_card() {
        let (st, audio_rx) = state();
        st.settings.lock().unwrap().suppressed_alert =
            crate::settings::SuppressedAlertBehavior::KeepSound;
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-sup-keep-a", "title_hint": "照常出声占卡"
            }),
            EventOrigin::Live,
        );
        let _ = audio_rx.try_recv().unwrap();
        let _ = audio_rx.try_recv().unwrap();

        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "completed",
                "session_id": "s-sup-keep-b", "title_hint": "照常出声压住",
                "message": "另一会话任务完成，声音应照常放出来。"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["suppressed"], json!(true));
        assert_eq!(response["sound_played"], json!(true));
        assert_eq!(st.pending(), 1, "轻级别提醒不进待处理");
        assert!(
            matches!(
                audio_rx.try_recv().unwrap(),
                AudioJob::Sound { level: 1, .. }
            ),
            "完成提醒的提示音照常放"
        );
        assert!(
            matches!(audio_rx.try_recv().unwrap(), AudioJob::Speak { .. }),
            "完成提醒的语音照常念"
        );
    }

    /// 「新提醒直接顶上屏」档：挂出错卡时来了待确认——待确认直接弹卡，
    /// 出错卡留在待处理清单里随时找回，声音照常。
    #[test]
    fn suppressed_alert_replace_puts_new_card_on_top() {
        let (st, audio_rx) = state();
        st.settings.lock().unwrap().suppressed_alert =
            crate::settings::SuppressedAlertBehavior::Replace;
        st.settings.lock().unwrap().notify_errors = true;

        // 挂一张出错卡（级别 3）。
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "error",
                "session_id": "s-sup-rep-a", "title_hint": "顶上屏占卡的出错"
            }),
            EventOrigin::Live,
        );
        let error_id = st
            .current_summary()
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap()
            .to_string();
        assert_eq!(st.pending(), 1);
        let _ = audio_rx.try_recv().unwrap();
        let _ = audio_rx.try_recv().unwrap();

        // 更低一级的待确认（级别 2）到达：命中压制条件，但按本档直接顶上屏。
        let response = st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "id": "sup-rep-b", "session_id": "s-sup-rep-b", "title_hint": "顶上屏的待确认"
            }),
            EventOrigin::Live,
        );
        assert_eq!(response["suppressed"], json!(null), "顶上屏走正常入账响应");
        assert_eq!(
            st.current_summary().get("id").and_then(|v| v.as_str()),
            Some("sup-rep-b"),
            "新提醒直接顶上屏"
        );
        assert_eq!(st.pending(), 2, "原出错卡留在待处理清单里");
        assert!(
            st.pending_items().iter().any(|r| r.id == error_id),
            "原重要提醒随时找回"
        );
        assert!(
            matches!(
                audio_rx.try_recv().unwrap(),
                AudioJob::Sound { level: 2, .. }
            ),
            "顶上屏的待确认照常出声"
        );
    }

    // ---------------- 第 5 波四项：停顿间隔 / 重呼补念 / 音色档 / 快捷静音时长 ----------------

    /// 停顿间隔（第 5 波 sound-voice-gap）：选了停顿档时，提示音立即入队、
    /// 语音等满间隔才入队，中间不插队其他任务。默认档（不停顿）与改动前
    /// 逐字一致——由既有用例守住，这里不重复。
    #[test]
    fn sound_voice_gap_delays_only_the_speak_job() {
        let (st, audio_rx) = state();
        st.settings.lock().unwrap().sound_voice_gap = SoundVoiceGap::OneSecond;
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-gap", "title_hint": "停顿间隔验收"
            }),
            EventOrigin::Live,
        );
        // 提示音立即入队。
        assert!(matches!(
            audio_rx.try_recv().unwrap(),
            AudioJob::Sound {
                level: 2,
                file: None,
                volume: None
            }
        ));
        // 停顿期内语音不应已经排队。
        assert!(
            matches!(audio_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "停顿期内语音不应已经排队"
        );
        // 等满间隔后语音到达（留足余量，轮询到点为止）。
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut speak_seen = false;
        while Instant::now() < deadline {
            match audio_rx.try_recv() {
                Ok(AudioJob::Speak { .. }) => {
                    speak_seen = true;
                    break;
                }
                Ok(job) => panic!("停顿期内不该有其他音频任务，却收到 {job:?}"),
                Err(mpsc::TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(50)),
                Err(err) => panic!("音频通道异常断开：{err:?}"),
            }
        }
        assert!(speak_seen, "等满停顿间隔后语音应入队");
    }

    /// 没发提示音（提示音开关关着）时不插停顿：语音照旧立即入队——停顿只插
    /// 在「紧随同一条提醒的提示音与语音之间」。
    #[test]
    fn sound_voice_gap_skipped_when_sound_is_off() {
        let (st, audio_rx) = state();
        {
            let mut s = st.settings.lock().unwrap();
            s.sound_voice_gap = SoundVoiceGap::OneAndHalfSeconds;
            s.sound = false;
        }
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-gap-nosound", "title_hint": "无提示音不停顿验收"
            }),
            EventOrigin::Live,
        );
        assert!(
            matches!(audio_rx.try_recv().unwrap(), AudioJob::Speak { .. }),
            "没发提示音时语音应立即入队"
        );
        assert!(matches!(
            audio_rx.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
    }

    /// 音色档换算（纯逻辑）：按轻重区分原样放行（现状）；全部柔和统一星号
    /// 轻音；全部清脆统一感叹号音——含重呼升级写死的级别 3。
    #[test]
    fn tone_adjusted_level_follows_setting() {
        assert_eq!(tone_adjusted_level(1, BeepTone::ByLevel), 1);
        assert_eq!(tone_adjusted_level(2, BeepTone::ByLevel), 2);
        assert_eq!(
            tone_adjusted_level(3, BeepTone::ByLevel),
            3,
            "按轻重区分＝现状"
        );
        for level in [1u8, 2, 3] {
            assert_eq!(
                tone_adjusted_level(level, BeepTone::AllSoft),
                1,
                "全部柔和统一星号轻音"
            );
            assert_eq!(
                tone_adjusted_level(level, BeepTone::AllCrisp),
                2,
                "全部清脆统一感叹号音"
            );
        }
    }

    /// 音色档对入账提示音生效：待确认默认感叹号音，全部柔和后换最轻星号音；
    /// 出错档在清脆档下也不再是最重的错误档音。
    #[test]
    fn beep_tone_respects_setting_on_alert_sound() {
        let (st, audio_rx) = state();
        st.settings.lock().unwrap().beep_tone = BeepTone::AllSoft;
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-tone", "title_hint": "音色柔和验收"
            }),
            EventOrigin::Live,
        );
        assert!(
            matches!(
                audio_rx.try_recv().unwrap(),
                AudioJob::Sound { level: 1, .. }
            ),
            "全部柔和：待确认也用星号轻音"
        );
        let _ = audio_rx.try_recv().unwrap(); // 随后的语音任务，与本条无关
        st.ack_all("test:clear-tone");

        st.settings.lock().unwrap().beep_tone = BeepTone::AllCrisp;
        st.settings.lock().unwrap().notify_errors = true;
        st.handle_event(
            json!({
                "kind": "event", "agent": "workbuddy", "event": "error",
                "session_id": "s-tone2", "title_hint": "音色清脆验收"
            }),
            EventOrigin::Live,
        );
        assert!(
            matches!(
                audio_rx.try_recv().unwrap(),
                AudioJob::Sound { level: 2, .. }
            ),
            "全部清脆：出错也用感叹号音，不再是最重的错误档音"
        );
    }

    /// 音色档对重呼升级的强制重警报音同样生效（写死的级别 3 按档换算）；
    /// 夜间轻声时段的强制轻音仍优先于「全部清脆」。
    #[test]
    fn beep_tone_applies_to_realert_heavy_and_yields_to_quiet() {
        let (st, audio_rx) = state();
        st.settings.lock().unwrap().beep_tone = BeepTone::AllSoft;
        st.play_realert_sound("workbuddy", 2, true);
        assert!(
            matches!(
                audio_rx.try_recv().unwrap(),
                AudioJob::Sound { level: 1, .. }
            ),
            "全部柔和：重呼升级也不用重警报音"
        );

        // 夜间轻声时段：强制最轻音优先于音色档。
        let (start, end) = window_covering_now();
        {
            let mut s = st.settings.lock().unwrap();
            s.beep_tone = BeepTone::AllCrisp;
            s.quiet_enabled = true;
            s.quiet_start_min = start;
            s.quiet_end_min = end;
        }
        st.play_realert_sound("workbuddy", 2, true);
        assert!(
            matches!(
                audio_rx.try_recv().unwrap(),
                AudioJob::Sound { level: 1, .. }
            ),
            "轻声时段强制轻音优先于全部清脆"
        );
    }

    /// 重呼补念档的纯逻辑：默认档从不补念（与现状一致）；升级档只在升级时刻
    /// 念；每次都念档两个时刻都念。
    #[test]
    fn realert_round_speaks_follows_setting() {
        assert!(!realert_round_speaks(RealertVoice::SoundOnly, false));
        assert!(
            !realert_round_speaks(RealertVoice::SoundOnly, true),
            "默认档与现状一致：从不补念"
        );
        assert!(!realert_round_speaks(RealertVoice::OnEscalation, false));
        assert!(
            realert_round_speaks(RealertVoice::OnEscalation, true),
            "升级时刻补念"
        );
        assert!(realert_round_speaks(RealertVoice::EveryRound, false));
        assert!(realert_round_speaks(RealertVoice::EveryRound, true));
    }

    /// 补念语音照常走判断链：静音、免打扰时段、会议模式、语音总开关任一生效
    /// 都不念；时段外照常念、文案按当前播报格式现场组装；夜间轻声时段念但
    /// 音量减半。
    #[test]
    fn realert_voice_respects_suppression_chain() {
        let (st, audio_rx) = state();
        let reminder = Reminder {
            id: "rv-1".into(),
            agent: "workbuddy".into(),
            agent_name: "WorkBuddy".into(),
            event: "needs_input".into(),
            event_label: event_label("needs_input").to_string(),
            level: 2,
            title: "补念验收".into(),
            project: "proj-a".into(),
            session_id: "s-rv".into(),
            session_short: "rv01".into(),
            cwd: r"E:\proj-a".into(),
            handoff: String::new(),
            message: "需要确认的内容".into(),
            occurred_at: util::now_iso(),
            duplicates: 1,
            transient: false,
            tool_confirm: None,
            privacy_masked: None,
        };

        // 静音中不补念。
        *st.mute_until.lock().unwrap() = Some(Instant::now() + Duration::from_secs(60));
        st.play_realert_voice(&reminder);
        assert!(
            matches!(audio_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "静音中不补念"
        );
        *st.mute_until.lock().unwrap() = None;

        // 语音总开关关着不补念。
        st.settings.lock().unwrap().voice = false;
        st.play_realert_voice(&reminder);
        assert!(
            matches!(audio_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "语音开关关着不补念"
        );
        st.settings.lock().unwrap().voice = true;

        // 会议模式不出语音。
        *st.meeting_until.lock().unwrap() = Some(Instant::now() + Duration::from_secs(600));
        st.play_realert_voice(&reminder);
        assert!(
            matches!(audio_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "会议模式不补念"
        );
        *st.meeting_until.lock().unwrap() = None;

        // 免打扰时段（无重要例外）不补念。
        let (start, end) = window_covering_now();
        {
            let mut s = st.settings.lock().unwrap();
            s.dnd_enabled = true;
            s.dnd_start_min = start;
            s.dnd_end_min = end;
        }
        st.play_realert_voice(&reminder);
        assert!(
            matches!(audio_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "免打扰时段不补念"
        );

        // 时段外照常补念：文案按当前播报格式（默认标准档）现场组装。
        st.settings.lock().unwrap().dnd_enabled = false;
        st.play_realert_voice(&reminder);
        let AudioJob::Speak { text, volume, .. } = audio_rx.try_recv().unwrap() else {
            panic!("应补念语音");
        };
        assert!(text.contains("WorkBuddy 需要你确认"), "{text}");
        assert_eq!(volume, 80, "非轻声时段按设置音量全量念");

        // 夜间轻声时段：补念但音量减半（80 → 40）。
        {
            let mut s = st.settings.lock().unwrap();
            s.quiet_enabled = true;
            s.quiet_start_min = start;
            s.quiet_end_min = end;
        }
        st.play_realert_voice(&reminder);
        assert!(
            matches!(
                audio_rx.try_recv().unwrap(),
                AudioJob::Speak { volume: 40, .. }
            ),
            "轻声时段补念音量减半"
        );
    }

    /// 快捷静音时长档（第 5 波 quick-mute-duration）：无参切换按设置档静音，
    /// 默认 30 分钟与现状一致；换档后下一次切换按新档执行。剩余秒数允许
    /// 刚过整秒刻度的 1 秒计时误差。
    #[test]
    fn toggle_mute_uses_quick_mute_setting() {
        let (st, _audio_rx) = state();
        // 默认 30 分钟（现状）。
        assert!(st.toggle_mute());
        let secs = st.mute_remaining_secs().expect("切换后应处于限时静音中");
        assert!(
            (1799..=1800).contains(&secs),
            "默认档应约 30 分钟，实际 {secs}"
        );
        // 再按一次取消。
        assert!(!st.toggle_mute());
        assert_eq!(st.mute_remaining_secs(), None);

        // 换 15 分钟档。
        st.settings.lock().unwrap().quick_mute_mins = 15;
        assert!(st.toggle_mute());
        let secs = st.mute_remaining_secs().expect("15 分钟档应静音中");
        assert!(
            (899..=900).contains(&secs),
            "15 分钟档应约 15 分钟，实际 {secs}"
        );
        assert!(!st.toggle_mute());

        // 换 2 小时档。
        st.settings.lock().unwrap().quick_mute_mins = 120;
        assert!(st.toggle_mute());
        let secs = st.mute_remaining_secs().expect("2 小时档应静音中");
        assert!(
            (7199..=7200).contains(&secs),
            "2 小时档应约 120 分钟，实际 {secs}"
        );
    }

    #[test]
    fn set_paused_and_meeting_controls_work() {
        let (st, _audio_rx) = state();
        assert!(!st.paused_active());
        assert!(st.set_paused(true));
        assert!(st.paused_active());
        assert!(st.set_paused(true));
        assert!(st.paused_active());
        assert!(!st.set_paused(false));
        assert!(!st.paused_active());

        assert!(!st.meeting_active());
        st.start_meeting_mode(30);
        assert!(st.meeting_active());
        let secs = st.meeting_remaining_secs().expect("meeting remaining");
        assert!((1799..=1800).contains(&secs), "actual {secs}");
        st.cancel_meeting_mode();
        assert!(!st.meeting_active());
        assert_eq!(st.meeting_remaining_secs(), None);
    }

    #[test]
    fn snooze_wake_and_session_cancel_work() {
        let (st, _audio_rx) = state();
        assert_eq!(st.snooze_reminder(None, 5), None);

        st.handle_event(
            serde_json::json!({
                "kind": "event",
                "agent": "codex",
                "event": "needs_input",
                "session_id": "s-snooze-1",
                "title_hint": "需要确认",
            }),
            EventOrigin::Live,
        );
        assert_eq!(st.pending(), 1);
        let target_id = st.pending_items()[0].id.clone();
        let res = st.snooze_reminder(Some(&target_id), 5);
        assert_eq!(res, Some((target_id.clone(), 5)));
        assert_eq!(st.pending(), 0);
        assert_eq!(st.snoozed_count(), 1);

        let token = lock_or_recover(&st.snoozed)[0].token;
        assert!(st.wake_snoozed(token));
        assert_eq!(st.snoozed_count(), 0);
        assert_eq!(st.pending(), 1);
        assert!(!st.wake_snoozed(token));

        // 回到对话自动清卡默认关闭时不撤销；开启后会撤销已延后的同会话提醒。
        let _ = st.snooze_reminder(Some(&target_id), 10);
        assert_eq!(st.snoozed_count(), 1);
        st.clear_for_session_for("s-snooze-1", UiSource::Card);
        assert_eq!(st.snoozed_count(), 1);
        st.settings.lock().unwrap().back_to_chat_clear = true;
        st.clear_for_session_for("s-snooze-1", UiSource::Card);
        assert_eq!(st.snoozed_count(), 0);
        assert_eq!(st.pending(), 0);
    }

    #[test]
    fn snooze_wake_at_iso_and_manual_wake_work() {
        let (st, _audio_rx) = state();
        st.handle_event(
            serde_json::json!({
                "kind": "event",
                "agent": "codex",
                "event": "needs_input",
                "session_id": "s-mw-1",
                "title_hint": "一",
            }),
            EventOrigin::Live,
        );
        st.handle_event(
            serde_json::json!({
                "kind": "event",
                "agent": "zcode",
                "event": "needs_input",
                "session_id": "s-mw-2",
                "title_hint": "二",
            }),
            EventOrigin::Live,
        );
        let ids: Vec<String> = st.pending_items().into_iter().map(|r| r.id).collect();
        assert_eq!(ids.len(), 2);
        let (_, _, wake_iso) = st
            .snooze_reminder_for(Some(&ids[0]), 5, UiSource::Main)
            .unwrap();
        assert!(chrono::DateTime::parse_from_rfc3339(&wake_iso).is_ok());
        let _ = st
            .snooze_reminder_for(Some(&ids[1]), 15, UiSource::Main)
            .unwrap();
        let summaries = st.snoozed_summaries();
        assert_eq!(summaries.len(), 2);
        assert!(summaries[0]["wake_at"].as_str().is_some());

        let woken_one = st.wake_snoozed_by_id(Some(&ids[0]), UiSource::Main);
        assert_eq!(woken_one, vec![ids[0].clone()]);
        assert_eq!(st.snoozed_count(), 1);
        assert_eq!(st.pending(), 1);

        let woken_rest = st.wake_snoozed_by_id(None, UiSource::Card);
        assert_eq!(woken_rest, vec![ids[1].clone()]);
        assert_eq!(st.snoozed_count(), 0);
        assert_eq!(st.pending(), 2);
        assert!(st.wake_snoozed_by_id(None, UiSource::Main).is_empty());
    }

    #[test]
    fn app_state_new_in_tests_uses_temp_history_file() {
        let (tx, _rx) = mpsc::channel();
        let st = AppState::new(tx);
        let hist = st.history_file.lock().unwrap().clone();
        assert!(hist.starts_with(std::env::temp_dir()), "{hist:?}");
        assert_ne!(hist, crate::history::history_file());
    }

    #[test]
    fn snooze_deduplicates_same_id_caps_queue_and_clears_mask_backed_out() {
        let (st, _audio_rx) = state();
        st.handle_event(
            serde_json::json!({
                "kind": "event",
                "agent": "codex",
                "event": "needs_input",
                "session_id": "s-dedup-snz",
                "title_hint": "重复延后",
            }),
            EventOrigin::Live,
        );
        let id = st.pending_items()[0].id.clone();
        // 经由主界面延后时 current 仍留着该提醒；再次延后同 ID 应去重并让旧 token 失效。
        let _ = st
            .snooze_reminder_for(Some(&id), 5, UiSource::Main)
            .unwrap();
        let old_token = lock_or_recover(&st.snoozed)[0].token;
        lock_or_recover(&st.mask_backed_out).insert(id.clone());
        let _ = st
            .snooze_reminder_for(Some(&id), 10, UiSource::Main)
            .unwrap();
        assert_eq!(st.snoozed_count(), 1);
        assert!(!lock_or_recover(&st.mask_backed_out).contains(&id));
        let new_token = lock_or_recover(&st.snoozed)[0].token;
        assert_ne!(old_token, new_token);
        assert!(!st.wake_snoozed(old_token));
        assert!(st.wake_snoozed(new_token));
        assert_eq!(st.snoozed_count(), 0);
        assert_eq!(st.pending(), 1);

        // 回到对话清卡时会同步清理 mask_backed_out。
        lock_or_recover(&st.mask_backed_out).insert(id.clone());
        st.settings.lock().unwrap().back_to_chat_clear = true;
        st.clear_for_session_for("s-dedup-snz", UiSource::Card);
        assert!(!lock_or_recover(&st.mask_backed_out).contains(&id));

        // 延后队列上限为 50。
        for i in 0..52 {
            st.handle_event(
                serde_json::json!({
                    "kind": "event",
                    "agent": "codex",
                    "event": "needs_input",
                    "session_id": format!("s-cap-{i}"),
                    "title_hint": format!("条目-{i}"),
                }),
                EventOrigin::Live,
            );
            let rid = st.pending_items()[0].id.clone();
            let _ = st
                .snooze_reminder_for(Some(&rid), 5, UiSource::Card)
                .unwrap();
        }
        assert_eq!(st.snoozed_count(), 50);
    }

    #[test]
    fn wake_snoozed_respects_dnd_hide_cards() {
        let (st, _audio_rx) = state();
        let now_min = local_minute_now();
        {
            let mut s = st.settings.lock().unwrap();
            s.dnd_enabled = true;
            s.dnd_start_min = now_min;
            s.dnd_end_min = (now_min + 60) % (24 * 60);
            s.dnd_hide_cards = true;
        }
        st.handle_event(
            serde_json::json!({
                "kind": "event",
                "agent": "codex",
                "event": "needs_input",
                "session_id": "s-dnd-wake",
                "title_hint": "免打扰唤醒",
            }),
            EventOrigin::Live,
        );
        let id = st.pending_items()[0].id.clone();
        let _ = st
            .snooze_reminder_for(Some(&id), 5, UiSource::Card)
            .unwrap();
        assert!(lock_or_recover(&st.current).is_none());
        let token = lock_or_recover(&st.snoozed)[0].token;
        assert!(st.wake_snoozed(token));
        assert_eq!(st.pending(), 1);
        assert!(lock_or_recover(&st.current).is_none());

        st.settings.lock().unwrap().dnd_hide_cards = false;
        let _ = st
            .snooze_reminder_for(Some(&id), 5, UiSource::Card)
            .unwrap();
        let token2 = lock_or_recover(&st.snoozed)[0].token;
        assert!(st.wake_snoozed(token2));
        assert!(lock_or_recover(&st.current).is_some());
    }

    #[test]
    fn mask_close_current_preserves_other_backed_out_entries() {
        let (st, _audio_rx) = state();
        st.handle_event(
            serde_json::json!({
                "kind": "event",
                "agent": "codex",
                "event": "needs_input",
                "session_id": "s-mask-1",
                "title_hint": "遮罩1",
            }),
            EventOrigin::Live,
        );
        st.handle_event(
            serde_json::json!({
                "kind": "event",
                "agent": "codex",
                "event": "needs_input",
                "session_id": "s-mask-2",
                "title_hint": "遮罩2",
            }),
            EventOrigin::Live,
        );
        let ids: Vec<String> = st.pending_items().into_iter().map(|r| r.id).collect();
        assert_eq!(ids.len(), 2);
        let (r1, r2) = (ids[0].clone(), ids[1].clone());

        {
            let mut backed = lock_or_recover(&st.mask_backed_out);
            backed.insert(r1.clone());
            backed.insert(r2.clone());
        }
        *lock_or_recover(&st.mask_shown) = Some(r1.clone());

        st.mask_close_current();
        st.dismiss(&r1, "mask:ack");

        assert!(lock_or_recover(&st.mask_shown).is_none());
        let backed = lock_or_recover(&st.mask_backed_out);
        assert!(!backed.contains(&r1));
        assert!(backed.contains(&r2));
        drop(backed);

        st.mask_close_any();
        assert!(lock_or_recover(&st.mask_backed_out).is_empty());
    }

    #[test]
    fn dedup_merge_updates_snoozed_duplicates_and_respects_dnd_hide() {
        let (st, _audio_rx) = state();
        let now_min = local_minute_now();
        {
            let mut s = lock_or_recover(&st.settings);
            s.dnd_enabled = true;
            s.dnd_start_min = now_min;
            s.dnd_end_min = (now_min + 60) % (24 * 60);
            s.dnd_hide_cards = true;
        }
        st.handle_event(
            serde_json::json!({
                "kind": "event",
                "agent": "codex",
                "event": "needs_input",
                "session_id": "s-dup-dnd",
                "title_hint": "重复免打扰",
            }),
            EventOrigin::Live,
        );
        assert!(st.in_dnd_window());
        assert_eq!(st.pending(), 1);
        // 即使免打扰隐藏卡片，重复事件也应正常合并并返回 deduped，计数同步到待处理与当前记录。
        let res_dnd = st.handle_event(
            serde_json::json!({
                "kind": "event",
                "agent": "codex",
                "event": "needs_input",
                "session_id": "s-dup-dnd",
                "title_hint": "重复免打扰",
            }),
            EventOrigin::Live,
        );
        assert_eq!(res_dnd["deduped"], serde_json::json!(true));
        assert_eq!(st.pending_items()[0].duplicates, 2);
        assert_eq!(
            lock_or_recover(&st.current).as_ref().map(|r| r.duplicates),
            Some(2)
        );

        // 延后后再收到重复事件，延后队列中的 duplicates 也应同步递增。
        let rid = st.pending_items()[0].id.clone();
        let _ = st
            .snooze_reminder_for(Some(&rid), 5, UiSource::Card)
            .unwrap();
        let res_snz = st.handle_event(
            serde_json::json!({
                "kind": "event",
                "agent": "codex",
                "event": "needs_input",
                "session_id": "s-dup-dnd",
                "title_hint": "重复免打扰",
            }),
            EventOrigin::Live,
        );
        assert_eq!(res_snz["deduped"], serde_json::json!(true));
        assert_eq!(lock_or_recover(&st.snoozed)[0].reminder.duplicates, 3);
    }

    #[test]
    fn enforce_map_cap_evicts_oldest_entries_only() {
        let base = Instant::now();
        let mut map = HashMap::new();
        map.insert("oldest".to_string(), base);
        map.insert("older".to_string(), base + Duration::from_secs(10));
        map.insert("newer".to_string(), base + Duration::from_secs(20));
        map.insert("newest".to_string(), base + Duration::from_secs(30));

        enforce_map_cap(&mut map, 3, |at| *at);
        assert_eq!(map.len(), 2);
        assert!(!map.contains_key("oldest"));
        assert!(!map.contains_key("older"));
        assert!(map.contains_key("newer"));
        assert!(map.contains_key("newest"));

        map.insert("latest".to_string(), base + Duration::from_secs(40));
        assert_eq!(map.len(), 3);
    }

    #[test]
    fn poll_back_to_chat_skips_oversized_and_non_json_hint_files() {
        let dir =
            std::env::temp_dir().join(format!("agentbell-poll-hint-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (st, _audio_rx) = state();
        lock_or_recover(&st.settings).back_to_chat_clear = true;

        for (sid, title) in [("s-ok", "正常"), ("s-big", "超大"), ("s-txt", "非JSON")] {
            st.handle_event(
                serde_json::json!({
                    "kind": "event",
                    "agent": "codex",
                    "event": "needs_input",
                    "session_id": sid,
                    "title_hint": title,
                }),
                EventOrigin::Live,
            );
        }
        assert_eq!(st.pending(), 3);

        // 第一轮建立基线：合法 json 记入基线，超大 json 与 txt 被忽略。
        std::fs::write(
            dir.join("ok.json"),
            r#"{"session_id":"s-ok","title":"t","cwd":"C:\\tmp","updated_at":"2026-12-19T10:00:00+08:00"}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("big.json"),
            format!(
                r#"{{"session_id":"s-big","title":"{}","cwd":"C:\\tmp","updated_at":"2026-12-19T10:00:00+08:00"}}"#,
                "x".repeat(300 * 1024)
            ),
        )
        .unwrap();
        std::fs::write(
            dir.join("other.txt"),
            r#"{"session_id":"s-txt","title":"t","cwd":"C:\\tmp","updated_at":"2026-12-19T10:00:00+08:00"}"#,
        )
        .unwrap();
        st.poll_back_to_chat_from(&dir);
        assert_eq!(st.pending(), 3);

        // 第二轮推进时间戳：只有合法 .json 触发清卡，超大 .json 与 .txt 均被跳过。
        std::fs::write(
            dir.join("ok.json"),
            r#"{"session_id":"s-ok","title":"t","cwd":"C:\\tmp","updated_at":"2026-12-19T10:01:00+08:00"}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("big.json"),
            format!(
                r#"{{"session_id":"s-big","title":"{}","cwd":"C:\\tmp","updated_at":"2026-12-19T10:01:00+08:00"}}"#,
                "x".repeat(300 * 1024)
            ),
        )
        .unwrap();
        std::fs::write(
            dir.join("other.txt"),
            r#"{"session_id":"s-txt","title":"t","cwd":"C:\\tmp","updated_at":"2026-12-19T10:01:00+08:00"}"#,
        )
        .unwrap();
        st.poll_back_to_chat_from(&dir);

        let left: Vec<String> = st
            .pending_items()
            .into_iter()
            .map(|r| r.session_id)
            .collect();
        assert_eq!(left.len(), 2);
        assert!(!left.contains(&"s-ok".to_string()));
        assert!(left.contains(&"s-big".to_string()));
        assert!(left.contains(&"s-txt".to_string()));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wake_snoozed_by_id_respects_dnd_hide_cards_and_handles_trimmed_target() {
        let (st, _audio_rx) = state();
        let now_min = local_minute_now();
        {
            let mut s = lock_or_recover(&st.settings);
            s.dnd_enabled = true;
            s.dnd_start_min = now_min;
            s.dnd_end_min = (now_min + 60) % (24 * 60);
            s.dnd_hide_cards = true;
        }
        st.handle_event(
            serde_json::json!({
                "kind": "event",
                "agent": "codex",
                "event": "needs_input",
                "session_id": "s-manual-dnd",
                "title_hint": "手动唤醒免打扰",
            }),
            EventOrigin::Live,
        );
        let id = st.pending_items()[0].id.clone();
        let _ = st
            .snooze_reminder_for(Some(&id), 5, UiSource::Card)
            .unwrap();
        assert!(lock_or_recover(&st.current).is_none());

        let padded = format!("  {id}  ");
        let woken = st.wake_snoozed_by_id(Some(&padded), UiSource::Card);
        assert_eq!(woken, vec![id.clone()]);
        assert_eq!(st.pending(), 1);
        assert!(lock_or_recover(&st.current).is_none());

        lock_or_recover(&st.settings).dnd_hide_cards = false;
        let _ = st
            .snooze_reminder_for(Some(&id), 5, UiSource::Card)
            .unwrap();
        let woken2 = st.wake_snoozed_by_id(Some(&padded), UiSource::Card);
        assert_eq!(woken2, vec![id]);
        assert!(lock_or_recover(&st.current).is_some());
    }

    #[test]
    fn handle_event_parses_boolean_transient_and_normalizes_agent_case() {
        let (st, _audio_rx) = state();
        {
            let mut s = lock_or_recover(&st.settings);
            s.notify_errors = true;
            s.auto_hide_secs = 8;
        }
        let res = st.handle_event(
            json!({
                "kind": "event",
                "agent": " Codex ",
                "event": " Error ",
                "session_id": "s-tr",
                "title_hint": "rate limit",
                "transient": true,
            }),
            EventOrigin::Live,
        );
        assert_eq!(res["accepted"], true);
        assert_eq!(st.pending(), 0, "transient error must not enter pending");
        let cur = lock_or_recover(&st.current)
            .clone()
            .expect("transient error should be displayed");
        assert!(cur.transient);
        assert_eq!(cur.agent, "codex");
        assert_eq!(cur.agent_name, "Codex");
        assert_eq!(st.auto_hide_secs_for(&cur), 8);

        lock_or_recover(&st.settings).muted_agents = vec!["codex".into()];
        let muted = st.handle_event(
            json!({
                "kind": "event",
                "agent": " CODEX ",
                "event": "completed",
                "session_id": "s-muted",
                "title_hint": "ignored",
            }),
            EventOrigin::Live,
        );
        assert_eq!(muted["accepted"], false);
        assert_eq!(muted["reason"], "agent_muted");
    }
}
