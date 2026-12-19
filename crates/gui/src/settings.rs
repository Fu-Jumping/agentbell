//! 设置：落在数据目录的 settings.json，启动时读回，改动即存。
//! 弹窗位置用九宫格枚举表达，place 负责把位置换算成屏幕坐标。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant};

use crate::state::AppState;

// ---------------- 开机自动启动 ----------------
// 与 agentbell-cli setup 用的是同一个注册表位置、同一个值名，
// 两边是同一个开关：谁写进去，谁删掉，互相都认。

/// 开机自启失败的原因（第 2 波三语）：具体的失败情形由本模块区分，
/// 用户可见的文案由调用方（apply_settings）按当前语言现场翻译——系统
/// 命令返回的原始错误（stderr）是外部原文，原样透传不机翻。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutostartFailure {
    /// 找不到后台程序文件。
    BackendMissing,
    /// 系统命令执行失败（带系统返回的原始错误文本）。
    System(String),
    /// 当前平台不支持开关自启（仅非 Windows 平台构造）。
    #[allow(dead_code)]
    Unsupported,
}

mod autostart {
    use super::AutostartFailure;
    use agentbell_core::paths;
    use std::path::PathBuf;

    /// 自启应指向的程序：优先安装目录里的正式版，安装目录里没有就用当前正在运行的这份。
    fn target_exe() -> PathBuf {
        let installed = paths::install_dir().join(paths::daemon_exe_name());
        if installed.exists() {
            installed
        } else {
            std::env::current_exe().unwrap_or(installed)
        }
    }

    #[cfg(not(test))]
    pub fn enabled() -> bool {
        agentbell_core::autostart::read_run_value()
            .map(|v| v.is_some())
            .unwrap_or(false)
    }

    pub fn enable() -> Result<(), AutostartFailure> {
        let exe = target_exe();
        if !exe.exists() {
            return Err(AutostartFailure::BackendMissing);
        }
        agentbell_core::autostart::write_run_value(&exe).map_err(AutostartFailure::System)
    }

    pub fn disable() -> Result<(), AutostartFailure> {
        agentbell_core::autostart::delete_run_value().map_err(AutostartFailure::System)
    }
}

/// 自启失败原因 → 当前语言的用户可见文案（纯逻辑换算，自动检查覆盖）：
/// 系统命令的原始错误文本是外部原文，按「失败：原文」的句式拼入。
fn autostart_error_text(failure: AutostartFailure, lang: agentbell_core::i18n::Lang) -> String {
    use agentbell_core::i18n::{t, t1, Key};
    match failure {
        AutostartFailure::BackendMissing => t(Key::AutostartBackendMissing, lang).to_string(),
        AutostartFailure::Unsupported => t(Key::AutostartUnsupported, lang).to_string(),
        AutostartFailure::System(raw) => t1(Key::AutostartFailed, lang, &raw),
    }
}

/// 弹窗在屏幕工作区（去掉任务栏后的可用区域）里的九宫格位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Position {
    TopLeft,
    TopCenter,
    TopRight,
    CenterLeft,
    Center,
    CenterRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl std::str::FromStr for Position {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "top_left" => Ok(Self::TopLeft),
            "top_center" => Ok(Self::TopCenter),
            "top_right" => Ok(Self::TopRight),
            "center_left" => Ok(Self::CenterLeft),
            "center" => Ok(Self::Center),
            "center_right" => Ok(Self::CenterRight),
            "bottom_left" => Ok(Self::BottomLeft),
            "bottom_center" => Ok(Self::BottomCenter),
            "bottom_right" => Ok(Self::BottomRight),
            _ => Err(()),
        }
    }
}

impl Position {
    /// 在工作区 (wx, wy, ww×wh) 内安放 cw×ch 的窗口，m 为边缘留白，返回窗口左上角坐标。
    #[allow(clippy::too_many_arguments)]
    pub fn place(self, wx: i32, wy: i32, ww: i32, wh: i32, cw: i32, ch: i32, m: i32) -> (i32, i32) {
        let raw_x = match self {
            Self::TopLeft | Self::CenterLeft | Self::BottomLeft => wx + m,
            Self::TopCenter | Self::Center | Self::BottomCenter => wx + (ww - cw) / 2,
            Self::TopRight | Self::CenterRight | Self::BottomRight => wx + ww - cw - m,
        };
        let raw_y = match self {
            Self::TopLeft | Self::TopCenter | Self::TopRight => wy + m,
            Self::CenterLeft | Self::Center | Self::CenterRight => wy + (wh - ch) / 2,
            Self::BottomLeft | Self::BottomCenter | Self::BottomRight => wy + wh - ch - m,
        };
        let x = raw_x.clamp(wx, (wx + ww - cw).max(wx));
        let y = raw_y.clamp(wy, (wy + wh - ch).max(wy));
        (x, y)
    }
}

/// 语音播报范围：念全部提醒，还是只念重要的（待确认与异常）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceScope {
    All,
    ImportantOnly,
}

/// 语音播报内容格式（第 2 波 voice-speech-format）：每条语音念到哪一层信息。
/// 「待确认/出错末尾追加详情」由 voice_details 单独控制，与这里的档位叠加生效。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceSpeechFormat {
    /// 极简：只念「助手名 + 状态」，不念对话标题——嫌每次念太长的人用。
    Minimal,
    /// 标准：助手名 + 状态 + 对话标题（默认，现状行为）。
    Standard,
    /// 含项目名：开头多念项目名，几个项目同时跑时只听标题分不清是谁；
    /// 没有真实项目名的提醒（空串、「本机」、「未命名项目」占位）自动省略，
    /// 此时与标准档念法一致。
    WithProject,
}

/// 多条语音撞车时的播报方式（第 2 波 voice-queue-mode）：几秒内连续弹出
/// 好几条提醒时怎么念。只影响语音，提示音每条照常响、不受本项影响。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceQueueMode {
    /// 依次念完（默认，现状行为）：一条不漏，新的排在后面等。
    Sequential,
    /// 只念最新一条（打断前一句）：新语音先清掉排队的旧语音、打断正在念的
    /// 前一句再开始；多助手并发时耳朵清净，代价是中间几条不念。
    InterruptLatest,
}

/// 普通级别提醒（已完成/普通通报）的提示形式（4.4）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NormalStyle {
    /// 完整提醒卡片（默认）。
    Card,
    /// 屏幕底边的轻量提示条：一行「助手名 + 事件 + 标题」，几秒后自动滑走。
    /// 待确认与出错永远走完整卡片，不受本项影响。
    Bar,
}

/// 提醒形式（4.3）：实时提醒弹自绘卡片，还是发 Windows 系统通知。二选一，
/// 避免同一提醒既弹卡又发通知的双重打扰。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertStyle {
    /// 弹自绘提醒卡片（默认，现状行为）。
    Card,
    /// Windows 系统通知：右下角滑出的系统样式通知条，自动留在通知中心留痕。
    /// 提醒照常入待处理清单、写历史留底、角标/胶囊/光晕计数，只是展示形式
    /// 不同；待确认的「常驻」语义由通知中心天然接手。显式查看（托盘
    /// 「显示最后一条」、待处理列表、历史回看）仍是完整卡片。
    SystemNotification,
}

/// 提醒卡片出现的屏幕（2.3）：多显示器时卡片落在哪一块。
/// 只接一块屏时设置页整行隐藏，没有选择的意义。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardScreen {
    /// 跟随鼠标所在的那块屏（原有行为，默认）。
    FollowMouse,
    /// 主屏：系统设置里标为主显示器的那块。
    Primary,
}

/// 提示音音量档（2.4）：只对自定义提示音生效——系统默认音只有 Windows 的
/// 三档固定轻重，没有音量旋钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundVolumeMode {
    /// 跟随 Windows 当前音量：播放端不做额外衰减（默认）。
    FollowSystem,
    /// 固定音量：按 sound_volume（1–100）播放。
    Fixed,
}

/// 启动后补发积压提醒的策略（2.9）：程序重新打开后（含开机自动启动）
/// 把后台没运行期间积下的提醒补弹出来，弹哪些由这里决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplayMode {
    /// 默认：重要提醒（待确认/异常）积多久都补发，普通通报只补最近一段保留时长内的。
    Normal,
    /// 只补重要提醒，普通通报一律不补（界面里对应的「只补重要」）。
    ImportantOnly,
    /// 全不补：只提醒程序重新打开之后新发生的事件，积压一律丢弃。
    None,
}

/// 普通通报补发的保留档（2.9）：只对默认策略生效，「只补重要」与「全不补」时普通
/// 通报一律不补，本项不起作用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifyReplayWindow {
    /// 最近 1 小时（原有默认行为）。
    OneHour,
    /// 最近 12 小时。
    TwelveHours,
    /// 最近 24 小时。
    TwentyFourHours,
    /// 不补：普通通报一律不补发。
    Off,
}

/// 同类提醒冷却（1.3 第 9 条）：同一会话同一事件的冷却期设置。冷却期内
/// 同类事件一律不重复弹卡，只并入已有那条的重复计数（连响报警照常按
/// 累计阈值触发，两者互补、各自独立生效）。默认关——沿用 5 秒连发合并的现状。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepeatCooldown {
    /// 关（默认）：只有 5 秒内的连发合并，行为与从前完全一致。
    Off,
    /// 冷却 1 分钟。
    OneMinute,
    /// 冷却 5 分钟。
    FiveMinutes,
}

/// 无人回应重呼的节奏档（本次任务 3）：首呼延时、每轮升级时刻与轮数三件套。
/// 「标准」就是原有写死的行为，作为默认档。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RealertPace {
    /// 温和：60 秒首呼，3 分钟升级最重警告音，共 2 轮。
    Gentle,
    /// 标准（默认，现状）：30 秒首呼，2 分钟升级，共 3 轮（约 6 分钟停止）。
    Standard,
    /// 执着：30 秒首呼，90 秒升级，共 5 轮（约 7 分半停止）。
    Persistent,
}

/// 提醒界面主题（形态细节 3）：卡片、细横条、遮罩、悬浮胶囊这几块自绘界面
/// 的深浅配色档。光晕本身是级别色光带，不受主题影响。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiTheme {
    /// 跟随系统（默认，现状行为）：不干预页面配色，交给界面框架读系统深浅的
    /// 现成能力（页面里 light-dark() 双值变量 + CSS color-scheme）；框架
    /// 读不了系统深浅时页面自行降级为固定深色。
    FollowSystem,
    /// 固定深色。
    Dark,
    /// 固定浅色。
    Light,
}

/// 悬浮胶囊停靠的屏幕角落（形态细节 2）：右下（默认，现状）/右上/左下/左上。
/// 贴边间距与避让沿用弹窗九宫格 `Position::place` 的现状写法，不另起一套。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapsulePosition {
    /// 右下角（默认，现状行为）。
    BottomRight,
    /// 右上角。
    TopRight,
    /// 左下角。
    BottomLeft,
    /// 左上角。
    TopLeft,
}

impl CapsulePosition {
    /// 换算成弹窗九宫格的角落位置：胶囊与卡片共用同一套贴边摆放逻辑
    /// （任务栏上方留 16 边距等），只换落点、不改算法。
    pub fn to_position(self) -> Position {
        match self {
            Self::BottomRight => Position::BottomRight,
            Self::TopRight => Position::TopRight,
            Self::BottomLeft => Position::BottomLeft,
            Self::TopLeft => Position::TopLeft,
        }
    }
}

/// 卡片空白处的点击动作（本次任务 1）：点卡片标题与正文区域时执行的操作。
/// 右下角跳转按钮与「知道了」按钮不受本项影响，各走各的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardClickAction {
    /// 打开对话（默认，现状）：与卡片右下角跳转按钮同一套落点档位。
    Session,
    /// 打开项目：跳工作区或项目文件夹，不走会话级深链。
    Workspace,
    /// 确认掉：与「知道了」一致——清卡，不代替任何真实确认。
    Ack,
}

/// 留底说明截断档（本次任务 2）：留底文件里「说明」内容的保留程度。
/// 只影响留底文件里的说明内容，卡片展示与语音播报不受影响；
/// 历史回看按留底文件内容展示，收紧的说明回看时同样收紧。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryMessageTruncate {
    /// 完整（默认，现状）：说明原样留底。
    Full,
    /// 只留前 100 字。
    #[serde(rename = "chars_100")]
    Chars100,
    /// 只留前 50 字。
    #[serde(rename = "chars_50")]
    Chars50,
    /// 只留类型：说明清空，提醒类型仍由记录里的类型字段保留（历史回看
    /// 仍看得出是待确认/已完成/出错）。
    TypeOnly,
}

/// 配额用量告警盯守的窗口范围（本次任务 2）：默认两个窗口都盯（现状行为），
/// 也可以只盯其中一个——被关掉的窗口不做告警，也不参与武装状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageWindowScope {
    /// 两个窗口都盯（默认，现状行为）。
    All,
    /// 只盯每周窗（Codex 快照里的 `7d` 窗）。
    Weekly,
    /// 只盯 5 小时窗（Codex 快照里的 `5h` 主窗）。
    FiveHour,
}

/// 全局快捷键的键位组合（本批）：设置页「快捷键」下拉里的固定预设档。
/// 只开放这几个少数派组合，避开系统与常用软件的重灾区；换算成系统键位
/// 描述的对照见 `HotkeyCombo::accelerator`（state.rs 注册时使用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyCombo {
    /// 不绑定（默认）：开着开关但没选键位时同样不占任何键。
    None,
    /// Ctrl+Alt+B（打开待处理列表的建议位）。
    CtrlAltB,
    /// Ctrl+Alt+P（暂停/恢复的建议位）。
    CtrlAltP,
    /// Ctrl+Alt+M（静音切换的建议位）。
    CtrlAltM,
    /// Ctrl+Alt+J。
    CtrlAltJ,
    /// Ctrl+Alt+K。
    CtrlAltK,
    /// Ctrl+Alt+H。
    CtrlAltH,
    /// Ctrl+Alt+空格。
    CtrlAltSpace,
    /// Ctrl+Shift+空格。
    CtrlShiftSpace,
}

impl HotkeyCombo {
    /// 换算成全局快捷键插件认识的键位描述（"ctrl+alt+b" 这类写法）；
    /// none 不绑定，返回 None。
    pub fn accelerator(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::CtrlAltB => Some("ctrl+alt+b"),
            Self::CtrlAltP => Some("ctrl+alt+p"),
            Self::CtrlAltM => Some("ctrl+alt+m"),
            Self::CtrlAltJ => Some("ctrl+alt+j"),
            Self::CtrlAltK => Some("ctrl+alt+k"),
            Self::CtrlAltH => Some("ctrl+alt+h"),
            Self::CtrlAltSpace => Some("ctrl+alt+space"),
            Self::CtrlShiftSpace => Some("ctrl+shift+space"),
        }
    }
}

/// 一个全局快捷键动作的绑定（本批）：启用开关 + 键位组合。
/// 默认不启用、不绑定——所有新设置的默认值都保持现状行为不变。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyBinding {
    /// 启用开关：关着时该动作不占任何键位。
    pub enabled: bool,
    /// 键位组合；none 表示未选键位（即使开着也不注册）。
    pub combo: HotkeyCombo,
}

impl Default for HotkeyBinding {
    fn default() -> Self {
        Self {
            enabled: false,
            combo: HotkeyCombo::None,
        }
    }
}

/// 卡片上的「知道了」与「点击卡片动作 = 确认掉」共用的确认范围（第 1 波）：
/// 多个对话并行挂着待处理时，点一张卡是否连带清掉其他对话的提醒。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AckScope {
    /// 清空全部待处理（默认，现状行为）：一次点击连后台挂着的其他提醒一起清。
    All,
    /// 仅确认当前这一条：只撤下正在展示的这张卡，其余留在待处理列表并顺带
    /// 切出列表视图接着处理。
    Current,
}

/// 重要卡片挂着时后到新提醒的处理（第 1 波）：待确认/出错卡正占着屏幕、
/// 又来了级别更低的提醒（例如挂待确认时任务完成、挂出错时来了待确认）时怎么办。
/// 同级别或更高级的新提醒不受本项影响，照常顶上屏。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuppressedAlertBehavior {
    /// 保留原卡且静音（默认，现状行为）：新提醒只在后台入账，一点动静没有。
    KeepSilent,
    /// 保留原卡但照常出声：原卡不动，新提醒的提示音与语音照常放。
    KeepSound,
    /// 新提醒直接顶上屏：原重要提醒留在待处理列表里随时找回。
    Replace,
}

/// 弹窗大小与字号档（第 3 波 card-density）：弹窗卡片（含轻量提示条与待处理
/// 列表）的整体松紧与字号三档。只改展示尺寸与字号，不影响提醒内容、语音
/// 与历史留底。三档的窗口逻辑尺寸见 [`CardDensity::card_size`] 等方法，
/// 页面侧字号与行距按 html[data-density] 整组覆盖，标准档即改动前现状。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardDensity {
    /// 紧凑：卡片更窄更矮、正文最多 2 行，小屏幕上省桌面空间。
    Compact,
    /// 标准（默认，现状行为）：宽 380、起步高 178、标题 16px、正文 12px 最多 6 行。
    Standard,
    /// 大字：字号与按钮整体放大，高分屏或离屏幕较远时更易读；
    /// 窗口宽与高度上限随之放宽，防止放大后的文字被裁。
    Large,
}

impl CardDensity {
    /// 完整卡片窗口的逻辑尺寸（宽, 起步高）。实际高度由页面量好后经
    /// resize_card 修正，这里只是弹出瞬间的占位基准；标准档与改动前
    /// 写死的 380×178 完全一致。
    pub fn card_size(self) -> (f64, f64) {
        match self {
            Self::Compact => (320.0, 140.0),
            Self::Standard => (380.0, 178.0),
            Self::Large => (460.0, 220.0),
        }
    }

    /// 轻量提示条窗口的逻辑尺寸（宽, 高）。标准档与改动前写死的 380×44 一致。
    pub fn bar_size(self) -> (f64, f64) {
        match self {
            Self::Compact => (320.0, 38.0),
            Self::Standard => (380.0, 44.0),
            Self::Large => (460.0, 50.0),
        }
    }

    /// 卡片内容高度的窗口上限。大字档同一内容占高更多，上限相应放宽
    /// 避免正文被裁；标准档与改动前写死的 460 一致。
    pub fn card_max_height(self) -> f64 {
        match self {
            Self::Compact => 400.0,
            Self::Standard => 460.0,
            Self::Large => 560.0,
        }
    }

    /// 推给卡片页面的档位名（页面据此切 html[data-density] 整组样式）。
    pub fn page_name(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Standard => "standard",
            Self::Large => "large",
        }
    }
}

/// 托盘图标左键单击动作（第 4 波 tray-left-click-action）：任务栏右下角的
/// 托盘小图标是平时点得最多的入口，点一下执行哪个动作由这里决定。
/// 右键菜单不受本项影响，各入口照常。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayClickAction {
    /// 智能切换（默认，现状行为）：待处理 2 条及以上直接开列表，否则显示
    /// 最后一条卡片。没有任何待处理时显示最后一条留底（也没有就不动作），
    /// 与改动前完全一致。
    Smart,
    /// 打开待处理列表：与托盘菜单「待处理列表」同一入口；没有待处理时不动作。
    PendingList,
    /// 打开历史记录：与托盘菜单「历史提醒」同一入口。
    History,
    /// 打开设置：与托盘菜单「设置」同一入口（已开着就聚焦）。
    Settings,
    /// 暂停/恢复切换：与托盘菜单「暂停/恢复（不限时）」同一入口。
    TogglePause,
}

/// 提示音与语音的停顿间隔（第 5 波 sound-voice-gap）：提示音与语音同时响时，
/// 在同一条提醒的「提示音起播 → 语音开念」之间插一小段停顿，先响一声引起
/// 注意再清楚念出内容。停顿只插在这两件事之间：发声线程与其余音频任务
/// 不受拖慢，没发提示音的场合（提示音开关关着）不插停顿。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundVoiceGap {
    /// 不停顿（默认，现状行为）：提示音与语音照旧先后紧挨着发出。
    None,
    /// 0.5 秒。
    #[serde(rename = "secs_0_5")]
    HalfSecond,
    /// 1 秒。
    #[serde(rename = "secs_1")]
    OneSecond,
    /// 1.5 秒。
    #[serde(rename = "secs_1_5")]
    OneAndHalfSeconds,
}

impl SoundVoiceGap {
    /// 档位换算成停顿时长；默认档必须是零时长，与改动前逐字一致。
    pub fn duration(self) -> Duration {
        match self {
            Self::None => Duration::ZERO,
            Self::HalfSecond => Duration::from_millis(500),
            Self::OneSecond => Duration::from_secs(1),
            Self::OneAndHalfSeconds => Duration::from_millis(1500),
        }
    }
}

/// 无人回应重呼时是否顺带补念语音（第 5 波 realert-repeat-voice）：重呼本就
/// 只放提示音不念话（默认，现状），离屏错过了第一遍播报时听不出是谁在等。
/// 补念的语音照常受静音、免打扰、全屏感知、会议模式、离席感知与语音总开关
/// 约束，文案按说话时刻的当前设置重新组装。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RealertVoice {
    /// 仅重放提示音（默认，现状行为）：重呼只有声、不念话。
    SoundOnly,
    /// 升级提醒时再念一遍：只在每轮换成重警报音的升级时刻补念。
    OnEscalation,
    /// 每次重呼都再念一遍：每轮的普通重放与升级时刻都补念。
    EveryRound,
}

/// 系统默认提示音的音色档（第 5 波 system-beep-tone）：Windows 系统音只有
/// 三档固定的轻重，重警报音（出错与重呼升级）在安静环境里特别刺耳。本项
/// 把所有走系统默认提示音的场合统一到一档音色，不用到处找音频文件。
/// 仅系统默认音生效：自定义提示音自带音色，不受影响。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BeepTone {
    /// 按轻重区分（默认，现状行为）：普通用星号轻音、待确认用感叹号提醒、
    /// 出错与重呼升级用重警报音。
    ByLevel,
    /// 全部柔和：统一星号轻音（含重呼升级的强制重警报音）。
    AllSoft,
    /// 全部清脆：统一感叹号音（含重呼升级的强制重警报音）。
    AllCrisp,
}

/// 界面语言档（第 2 波多语言）：跟随系统语言（默认）/固定简体中文/固定
/// 繁体中文/固定英文/固定日文/固定西班牙文。五种语言覆盖桌面全界面与后台文案（托盘、系统通知、
/// 配额告警、测试提醒、报错与 CSV 导出）。「跟随系统」档的探测不在本结构
/// 的 Default 里做（Default 必须零耗时、不做系统调用），取生效语言时由
/// `crate::lang::system_lang()` 现场解析并缓存。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiLanguage {
    /// 跟随系统语言（默认，现状行为）：老配置文件缺失本字段时同样落到本档。
    Auto,
    /// 固定简体中文。
    ZhCn,
    /// 固定繁体中文（地道台湾界面用语）。
    ZhTw,
    /// 固定英文。
    En,
    /// 固定日语。
    Ja,
    /// 固定西班牙语。
    Es,
}

impl UiLanguage {
    /// 解析成实际生效语言：固定档直接返回；「跟随系统」按系统显示语言
    /// （进程内缓存）解析。这是唯一把档位变成语言的出口，托盘、通知、
    /// 报错、导出与窗口推送都用它。settings.json 里的存盘写法由 serde 的
    /// snake_case 直接落盘（auto / zh_cn / zh_tw / en / ja / es），窗口推送的
    /// 代号用 Lang::code，二者一一对应。
    pub fn resolve(self, system: agentbell_core::i18n::Lang) -> agentbell_core::i18n::Lang {
        use agentbell_core::i18n::Lang;
        match self {
            Self::Auto => system,
            Self::ZhCn => Lang::ZhCn,
            Self::ZhTw => Lang::ZhTw,
            Self::En => Lang::En,
            Self::Ja => Lang::Ja,
            Self::Es => Lang::Es,
        }
    }
}

/// 项目目录路径的写法归一化（第 1 波「按项目目录屏蔽」）：统一小写（Windows
/// 路径不区分大小写）、正反斜杠统一成反斜杠、合并连续斜杠并去掉尾部斜杠、
/// 去首尾空白。同一目录在事件载荷、历史留底与设置清单里写法各异，归一化后
/// 才能比对命中；非 ASCII 字符（中文路径等）不受小写化影响。
pub fn normalize_dir_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    let mut out = String::with_capacity(trimmed.len());
    let mut last_was_slash = false;
    for ch in trimmed.chars() {
        if ch == '/' || ch == '\\' {
            if last_was_slash {
                continue; // 合并连续斜杠
            }
            out.push('\\');
            last_was_slash = true;
        } else {
            out.push(ch.to_ascii_lowercase());
            last_was_slash = false;
        }
    }
    out
}

/// 「按项目目录屏蔽」的命中判定（第 1 波）：事件里的工作目录归一化后与屏蔽
/// 清单逐条比对。清单为空、事件没有工作目录（配额用量告警这类无目录的内部
/// 提醒）都不命中。
pub fn project_dir_muted(muted: &[String], cwd: &str) -> bool {
    let norm = normalize_dir_path(cwd);
    !norm.is_empty() && muted.iter().any(|entry| normalize_dir_path(entry) == norm)
}

/// 合并「历史出现过的项目目录」与「已屏蔽的项目目录」（第 1 波）：按归一化
/// 写法去重，同一目录只出一行。历史里有的沿用留底里首次出现的原样写法；
/// 清单里多出的（已屏蔽但历史已不见）按清单写法补在后面——清单存盘前已被
/// normalize_dir_path 归一化成规范写法，与留底里的原样写法精确比较永远
/// 对不上，合并必须走同一套归一化口径，否则同一目录会在设置页出现两行。
pub fn merge_project_dirs(seen: Vec<String>, muted: Vec<String>) -> Vec<String> {
    let mut cwds = seen;
    let mut norms: Vec<String> = cwds.iter().map(|cwd| normalize_dir_path(cwd)).collect();
    for cwd in muted {
        let norm = normalize_dir_path(&cwd);
        if norm.is_empty() || norms.contains(&norm) {
            continue;
        }
        norms.push(norm);
        cwds.push(cwd);
    }
    cwds
}

/// 「按关键词屏蔽」存盘前的清洗（第 6 波 mute-keywords）：逐词去首尾空白、
/// 剔除空词、按不区分大小写去重（保留首个原始写法）；词条里还夹着中英文
/// 逗号或换行时再拆一次——设置页输入框已按分隔符拆好，这里兜住手改
/// settings.json 直接写整串的情况。空词必须剔除：空串能匹配一切内容，
/// 误填多余逗号若被当成词，会把全部提醒都屏蔽掉。
pub fn sanitize_muted_keywords(raw: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in raw {
        for part in item.split([',', '，', '\n', '\r']) {
            let word = part.trim();
            if word.is_empty() {
                continue;
            }
            if out
                .iter()
                .any(|kept| kept.to_lowercase() == word.to_lowercase())
            {
                continue;
            }
            out.push(word.to_string());
        }
    }
    out
}

/// 「按关键词屏蔽」的命中判定（第 6 波 mute-keywords）：不区分大小写地在
/// 提醒标题与说明里找屏蔽词，命中返回该词（供流水账记录是哪个词拦下的），
/// 都没命中返回 None。清单为空不命中；空词（清洗已剔除，这里防御性兜住）
/// 不命中——绝不把空串当词，防止整批提醒被误屏蔽。
pub fn muted_keyword_hit(keywords: &[String], title: &str, message: &str) -> Option<String> {
    let title_lc = title.to_lowercase();
    let message_lc = message.to_lowercase();
    keywords.iter().find_map(|word| {
        let word = word.trim();
        if word.is_empty() {
            return None;
        }
        let lc = word.to_lowercase();
        if title_lc.contains(&lc) || message_lc.contains(&lc) {
            Some(word.to_string())
        } else {
            None
        }
    })
}

/// 「补充终端/编辑器程序名」存盘前的清洗（第 7 波 terminal-match-rules）：
/// 逐条去首尾空白、转小写、剔空条目、没写后缀的自动补上 `.exe`（匹配按
/// 「路径以名单里的名字结尾」进行，补齐后两种写法收成同一条），词条里还夹着
/// 中英文逗号/分号/换行时再拆一次——设置页输入框已按分隔符拆好，这里兜住
/// 手改 settings.json 直接写整串的情况。空条目必须剔除：空串做后缀匹配
/// 会把一切进程都认成终端。
pub fn sanitize_exe_names(raw: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in raw {
        for part in item.split([',', '，', ';', '；', '\n', '\r']) {
            let mut name = part.trim().to_lowercase();
            if name.is_empty() {
                continue;
            }
            if !name.ends_with(".exe") {
                name.push_str(".exe");
            }
            if out.iter().any(|kept| kept == &name) {
                continue;
            }
            out.push(name);
        }
    }
    out
}

/// 「优先切回终端窗口」的助手清单存盘前的清洗（第 7 波 agent-handoff-preference）：
/// 逐条去首尾空白、转小写（助手标识一律小写）、剔空条目、按小写去重；
/// 词条里还夹着中英文逗号/换行时再拆一次，兜住手改配置文件的整串写法。
pub fn sanitize_agent_ids(raw: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in raw {
        for part in item.split([',', '，', '\n', '\r']) {
            let id = part.trim().to_lowercase();
            if id.is_empty() {
                continue;
            }
            if out.iter().any(|kept| kept == &id) {
                continue;
            }
            out.push(id);
        }
    }
    out
}

/// 用户可调的全部设置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 弹窗出现的位置，默认右下角。
    pub position: Position,
    /// 提示音（系统提示音）开关。
    pub sound: bool,
    /// 中文语音播报开关。
    pub voice: bool,
    /// 语音音量 0–100。
    pub voice_volume: u8,
    /// 开机自动启动；设置文件里没这一项时，以注册表里的真实状态为准（见 load）。
    pub autostart: bool,
    /// 错误型提醒（运行出错）是否弹卡片。默认关闭。
    pub notify_errors: bool,
    /// 自定义提示音的副本路径；None 表示用系统默认提示音。
    /// 文件由 `pick_sound_file` 复制到数据目录的 sounds/ 下，用户删掉原文件不影响。
    /// 也是三档提示音（sound_file_completed 等）没单独配置时的退路。
    pub sound_file: Option<String>,
    /// 待确认/出错提醒时，语音末尾追加「要确认的是…/原因是…」念出详情前 30 字。默认开。
    pub voice_details: bool,
    /// 语音播报范围：默认念全部提醒。
    pub voice_scope: VoiceScope,
    /// 朗读嗓音：本机中文人声的标识（来自「嗓音」下拉的列表）；None 表示系统默认人声。
    pub voice_id: Option<String>,
    /// 朗读语速，Windows 朗读接口的 -10（最慢）到 10（最快）；默认 -1，沿用原有略慢一档。
    pub voice_rate: i32,
    /// 语音播报内容格式（第 2 波）：极简 / 标准（默认，现状）/ 含项目名。
    /// 「待确认/出错念详情」的追加不受本项影响，照常叠加在末尾。
    pub voice_speech_format: VoiceSpeechFormat,
    /// 多条语音撞车时的播报方式（第 2 波）：依次念完（默认，现状）/
    /// 只念最新一条（新语音打断前一句）。提示音不在此列，每条照常响。
    pub voice_queue_mode: VoiceQueueMode,
    /// 三档提示音各自的副本路径（已完成/待确认/出错）；某档没配就退回全局 sound_file。
    pub sound_file_completed: Option<String>,
    pub sound_file_needs_input: Option<String>,
    pub sound_file_error: Option<String>,
    /// 夜间轻声（安静时段）：时段内提示音一律换成最轻的星号音、语音音量减半。
    pub quiet_enabled: bool,
    /// 安静时段开始（当日分钟数 0–1439，如 23:00 = 1380）。
    pub quiet_start_min: u32,
    /// 安静时段结束（同上；起止支持跨零点，如 23:00–08:00）。
    pub quiet_end_min: u32,
    /// 免打扰时段：时段内不出声、不念话，卡片照常弹出并照常计数。
    pub dnd_enabled: bool,
    /// 免打扰时段开始（当日分钟数 0–1439，如 22:00 = 1320）。
    pub dnd_start_min: u32,
    /// 免打扰时段结束（同上；起止支持跨零点，如 22:00–07:00）。
    pub dnd_end_min: u32,
    /// 免打扰时段内连卡片也不弹（想彻底清净的人用；提醒仍计入待处理清单）。
    pub dnd_hide_cards: bool,
    /// 时段内重要提醒照常响（本次任务 1）：开着时，免打扰时段与夜间轻声时段内，
    /// 待确认与出错提醒照常出声念话，轻级别仍静音；卡片弹出行为不变。默认关。
    pub dnd_important_bypass: bool,
    /// 无人回应时再喊一声：重要提醒弹卡后按「节奏」档隔一阵重放提示音再升级
    /// 警告音（首呼延时/升级时刻/轮数见 `realert_pace`）；用户点「知道了」
    /// 或该会话有新动态即停。
    pub realert: bool,
    /// 无人回应重呼的节奏档（本次任务 3）：温和 / 标准（默认，现状）/ 执着。
    pub realert_pace: RealertPace,
    /// 普通提醒（已完成/普通通报）与临时卡片自动收起的秒数（2.1）。
    /// 可选 5/8/15/30 秒；0 表示不自动收起，点掉才走。默认 8 秒。
    pub auto_hide_secs: u32,
    /// 待确认卡片是否也按停留时长自动收起（2.2）。默认关（保持常驻不动）；
    /// 打开后卡片到点收起，但提醒仍留在待处理清单里，托盘角标照常显示数量，
    /// 托盘列表随时找得回。
    pub needs_input_auto_hide: bool,
    /// 普通级别（已完成/普通通报）的提示形式（4.4）：完整卡片，或屏幕底边的
    /// 轻量提示条。待确认与出错不受影响，仍走完整卡片。
    pub normal_style: NormalStyle,
    /// 细横条弹出后自动滑走的秒数（形态细节 1）：固定档 3/5/8 秒，界外的值在
    /// 保存时回到默认 5（与原有写死的滑走时长一致）。只对细横条形态生效，
    /// 完整卡片走「停留时长」，两者互不相干。
    pub bar_linger_secs: u32,
    /// 提醒界面主题（形态细节 3）：跟随系统（默认，现状）/深色/浅色，作用于
    /// 卡片、细横条、遮罩与悬浮胶囊的自绘配色；光晕是级别色光带，不受影响。
    pub ui_theme: UiTheme,
    /// 启动后补发积压提醒的策略（2.9）：默认「重要全补、普通通报只补最近 1 小时」。
    pub replay_mode: ReplayMode,
    /// 普通通报补发的保留档（2.9）：最近 1 小时/12 小时/24 小时/不补。
    pub notify_replay_window: NotifyReplayWindow,
    /// 提醒卡片出现的屏幕（2.3）：默认跟随鼠标，可选主屏。
    pub card_screen: CardScreen,
    /// 提示音音量档（2.4）：跟随 Windows / 固定音量。仅自定义提示音生效。
    pub sound_volume_mode: SoundVolumeMode,
    /// 固定音量的刻度（1–100），sound_volume_mode 为 fixed 时使用。
    pub sound_volume: u8,
    /// 助手专属提示音（3.4）：助手标识 → 提示音副本路径。文件由 `pick_sound_file`
    /// 复制进数据目录；取音顺序变为「助手专属 → 事件档位 → 全局 → 系统默认」，
    /// 表里没登记的助手沿用后面的层。
    pub agent_sound_files: HashMap<String, String>,
    /// 按助手关闭提醒（2.7）：列表里的助手一切提醒不入账——不弹卡、不出声、
    /// 不计数（入账最前面就滤掉）。不在列表里的助手默认全开。
    pub muted_agents: Vec<String>,
    /// 全屏时自动静音（3.5）：最前面的窗口铺满整块显示器（会议共享屏幕、全屏
    /// 视频、游戏）时提示音与语音全部跳过，卡片照常弹出。默认关。
    pub fullscreen_mute: bool,
    /// 全屏时重要提醒照常响（本次任务 2）：开着时全屏静音只压轻级别（已完成/
    /// 普通通报），待确认与出错照常出声念话。默认关（保持全屏一律无声的现状）。
    pub fullscreen_important_bypass: bool,
    /// 有人敲键盘时不出语音（1.3-2 离席感知）：最近几分钟内有键鼠活动（人在场）
    /// 只弹卡加提示音、不念话；键鼠空闲超过阈值（视为离席）恢复照常念。默认关。
    pub presence_voice_suppress: bool,
    /// 离席感知的空闲阈值分钟数（1.3-2）：固定档 1/3/5/10，界外的值在保存时
    /// 回到默认 3。
    pub presence_idle_mins: u32,
    /// 常驻提醒指示三件套（4.1/4.2/4.5）：有未确认提醒时常驻可见的三个部件，
    /// 可任意组合——托盘角标最轻、边缘光晕居中、悬浮胶囊最重。默认只开托盘
    /// 角标（沿用既有行为），光晕与胶囊按需打开。
    /// 托盘角标：托盘小图标上的数字与颜色（4.1）。
    pub indicator_tray_badge: bool,
    /// 屏幕边缘光晕：四边一圈级别色呼吸灯（4.2），鼠标穿透不可点。
    pub indicator_edge_glow: bool,
    /// 悬浮胶囊：屏幕角落的迷你计数，点击打开待处理列表（4.5），
    /// 停靠哪个角落由 capsule_position 决定（默认右下＝现状）。
    pub indicator_capsule: bool,
    /// 悬浮胶囊停靠的屏幕角落（形态细节 2）：右下（默认，现状）/右上/左下/左上。
    /// 换档即时把胶囊挪到新角落；贴边间距与避让沿用现状写法。
    pub capsule_position: CapsulePosition,
    /// 全屏聚焦遮罩（4.7）：待确认/出错提醒挂满设定分钟还没确认时，升级为
    /// 半透明遮罩盖住主屏工作区、中央一张放大确认卡（只有「知道了」「打开对话」
    /// 两个按钮）。默认关——它是重呼之后的最后一级干预，慎用。定时独立于
    /// 「无人回应再喊一声」：重呼关着遮罩也能开，但都要求提醒仍在待处理清单里。
    pub mask_enabled: bool,
    /// 遮罩超时档（4.7）：固定档 3/5/10 分钟，界外的值在保存时回到默认 5。
    pub mask_timeout_mins: u32,
    /// 提醒形式（4.3）：弹卡片（默认）或系统通知，二选一避免双重弹。
    /// 选系统通知时实时提醒不再弹自绘卡片，改发 Windows 系统通知。
    pub alert_style: AlertStyle,
    /// 同类提醒冷却（1.3 第 9 条）：冷却期内同类事件不重复弹卡、只累计次数。
    /// 默认关，保持 5 秒连发合并的现状行为。
    pub repeat_cooldown: RepeatCooldown,
    /// 连响报警阈值档（本次任务 4）：同一提醒短时间重复累计到这次数时，额外
    /// 放一声急促的双响。固定档 3/5/10 次，界外的值在保存时回到默认 5
    /// （与原有写死的阈值一致）。
    pub rapid_repeat_threshold: u32,
    /// 小任务不弹卡（1.3 第 1 条忙碌阈值）：开着时，从「用户发新指令」（开始信号）
    /// 到提醒不足阈值的轻级别提醒（已完成/普通通报）整体跳过——不弹卡、不出声、
    /// 不计入待处理，历史留底照写。待确认与出错永远不受影响；探不到开始信号的
    /// 助手照常提醒（宁可多提醒也不误吞）。默认关。
    pub small_task_skip: bool,
    /// 忙碌阈值档（1.3 第 1 条）：任务从开始信号到提醒相隔多少秒才算「长任务」。
    /// 固定档 10/20/60 秒，界外的值在保存时回到默认 20。
    pub small_task_threshold_secs: u32,
    /// 回到对话自动清卡（1.3 第 3 条）：开着时，某会话一收到「用户回到对话」
    /// 信号（用户在该对话发出新指令）就清掉它挂着的全部待处理提醒——不弹卡
    /// 不出声也不再催，历史留底保留。清卡不是确认，不触发任何确认动作。
    /// 默认关。
    pub back_to_chat_clear: bool,
    /// 配额用量告警（1.3 第 5 条）：开着时后台定时读本机 Codex 会话文件里的
    /// 限额快照（服务端口径的真实数据，只读本机文件、不联网），额度剩余首次跌破
    /// 两档告警阈值（`usage_tier1`/`usage_tier2`，可在设置页自定）时各弹一条
    /// 「用量告警」通报卡，附重置倒计时。同一窗口期每档只报一次，窗口重置后
    /// 重新武装。默认关。
    pub usage_alert: bool,
    /// 配额用量的检查间隔档（1.3 第 5 条）：固定档 5/15/30 分钟，界外的值在
    /// 保存时回到默认 5。快照只在 Codex 工作时更新，检查得再密也不会更准。
    pub usage_poll_mins: u32,
    /// 配额用量告警的第一档阈值（本次任务 1）：剩余跌破这一档时先弹一张卡。
    /// 允许 5–50 的整数，界外的值在保存时回落默认 20（现状写死的阈值）。
    pub usage_tier1: u32,
    /// 配额用量告警的第二档阈值（本次任务 1）：必须低于第一档；界外或与第一档
    /// 冲突时回落默认 10（现状写死的阈值），极端组合整对回落默认 20/10，
    /// 见 [`clamp_usage_tiers`]。
    pub usage_tier2: u32,
    /// 配额用量告警盯守的窗口范围（本次任务 2）：都盯（默认，现状）/只盯每周窗/
    /// 只盯 5 小时窗。被关掉的窗口不做告警，也不参与武装状态。
    pub usage_scope: UsageWindowScope,
    /// 自动识别终端窗口（1.3 组 1 第 4 条）：点击卡片时自动在本机找出
    /// 「发起会话的终端窗口」（按标题里的项目路径/文件夹名与已知终端进程
    /// 排候选）切到前台，找不到候选再退到打开项目目录。关掉则回到
    /// 「目录档直达、窗口档只认各家专属配置」的现状行为。默认开。
    pub auto_detect_terminal: bool,
    /// 卡片空白处的点击动作（本次任务 1）：点卡片标题与正文区域执行的操作，
    /// 打开对话（默认，现状）/打开项目/确认掉；右下角跳转按钮与「知道了」
    /// 按钮不受影响。
    pub card_click_action: CardClickAction,
    /// 「知道了」防误触（本次任务 2）：开着时卡片上的「知道了」第一次点击
    /// 变为「再点一次确认」，2 秒内点第二次才生效，超时自动还原；确认动作
    /// 语义不变，待处理列表行内的「×」确认不在此列。默认关。
    pub ack_double_click: bool,
    /// 保留提醒历史（本次任务 1）：默认开（现状）。关掉后提醒入账不再新增
    /// 留底，已有留底文件保持原样不动（不主动清空；想清空就点历史分区的
    /// 「清空历史记录」，第 4 波起界面可直接清）。
    pub history_keep: bool,
    /// 历史保留天数档（本次任务 1）：固定档 3/7/30 天，界外的值在保存时
    /// 回到默认 7。程序启动与每天首次入账时按留底记录的发生时间清理过期条目。
    pub history_keep_days: u32,
    /// 留底说明截断档（本次任务 2）：完整（默认，现状）/100 字/50 字/只留类型。
    /// 只影响留底文件里的说明内容，卡片展示与语音播报不受影响。
    pub history_message_truncate: HistoryMessageTruncate,
    /// 全局快捷键（本批）：打开待处理列表的绑定。默认不启用、不绑定。
    pub hotkey_open_list: HotkeyBinding,
    /// 全局快捷键（本批）：暂停/恢复切换的绑定。默认不启用、不绑定。
    pub hotkey_toggle_pause: HotkeyBinding,
    /// 全局快捷键（本批）：静音切换的绑定。默认不启用、不绑定。
    pub hotkey_toggle_mute: HotkeyBinding,
    /// 按提醒类型开关（第 1 波）：任务完成（completed）时是否提醒。
    /// 关掉后不弹卡、不出声、不计数、不留底。默认开（与现状完全一致）。
    pub notify_completed: bool,
    /// 按提醒类型开关（第 1 波）：普通通报（notify）时是否提醒。
    /// 关掉后不弹卡、不出声、不计数、不留底。默认开（与现状完全一致）。
    /// 待确认保持常开；运行出错由 notify_errors、配额告警由 usage_alert 各自控制。
    pub notify_notify: bool,
    /// 按项目目录屏蔽（第 1 波）：清单里的项目目录一切提醒在入账前就滤掉——
    /// 不弹卡、不出声、不计数、不留底，与按助手屏蔽同一语义。默认空（全部
    /// 项目正常提醒）；比对按归一化后的写法（见 [`normalize_dir_path`]）。
    pub muted_projects: Vec<String>,
    /// 卡片「知道了」与「点击卡片动作 = 确认掉」的确认范围（第 1 波）：
    /// 清空全部（默认，现状）或仅确认当前这一条。
    pub ack_scope: AckScope,
    /// 重要卡片挂着时后到新提醒的处理（第 1 波）：保留原卡且静音（默认，现状）/
    /// 保留原卡但照常出声 / 新提醒直接顶上屏。
    pub suppressed_alert: SuppressedAlertBehavior,
    /// 弹窗大小与字号（第 3 波 card-density）：紧凑 / 标准（默认，现状）/ 大字。
    /// 换档即时生效：挂着的卡片当场按新档重排，窗口宽度与高度上限随之联动，
    /// 防止大字档文字被裁。
    pub card_density: CardDensity,
    /// 防窥模式（第 3 波 card-privacy-hide-details）：开着时弹出的卡片、待处理
    /// 列表、全屏确认卡与 Windows 系统通知只展示助手名、提醒类型与对话标题，
    /// 正文详情与项目名不再展示。历史留底不受影响，事后回看仍是完整内容；
    /// 托盘「显示最后一条」这类显式查看保持完整（点了就是要看全）。
    /// 默认关（完整显示，与现状一致）。
    pub privacy_hide_details: bool,
    /// 托盘图标左键单击动作（第 4 波 tray-left-click-action）：智能切换（默认，
    /// 现状）/待处理列表/历史记录/设置/暂停恢复切换。下一次点击生效；
    /// 右键菜单不受影响。
    pub tray_click_action: TrayClickAction,
    /// 提示音与语音的停顿间隔（第 5 波 sound-voice-gap）：同时开提示音与语音时，
    /// 在同一条提醒的提示音与语音之间插入的停顿。默认不停顿（现状行为）；
    /// 停顿由异步等待承担，不拖慢发声线程与其余音频任务。
    pub sound_voice_gap: SoundVoiceGap,
    /// 无人回应重呼时是否顺带补念语音（第 5 波 realert-repeat-voice）：仅提示音
    /// （默认，现状）/升级时再念/每次都念。重呼关闭时本项不起作用；补念照常
    /// 受静音、免打扰、全屏感知、会议模式、离席感知与语音总开关约束。
    pub realert_voice: RealertVoice,
    /// 系统默认提示音的音色档（第 5 波 system-beep-tone）：按轻重区分（默认，
    /// 现状）/全部柔和/全部清脆。仅走系统默认提示音的场合生效（含自定义音频
    /// 放不出来时退回的系统音与重呼升级的强制重警报音）；自定义提示音不受影响。
    pub beep_tone: BeepTone,
    /// 快捷静音默认时长（第 5 波 quick-mute-duration）：无参的静音切换（全局
    /// 快捷键与指令通道的无参静音共用这一入口）按这一档静音，分钟档见
    /// [`clamp_quick_mute_mins`]；托盘菜单里选定时长的静音不受影响。
    pub quick_mute_mins: u32,
    /// 按关键词屏蔽（第 6 波 mute-keywords）：标题或说明里带这些词的提醒在
    /// 入账前就滤掉——不弹卡、不出声、不计数、不留底，与按助手/按项目屏蔽
    /// 同一语义；不区分大小写，命中记运行流水账。默认空（不按关键词屏蔽，
    /// 与现状完全一致）。存盘前经 [`sanitize_muted_keywords`] 清洗。
    pub muted_keywords: Vec<String>,
    /// 配额重置恢复提醒（第 6 波 quota-reset-notify）：开着时，本周期触发过
    /// 低额度告警且在盯守范围内的额度窗口，到达记录的重置时刻后弹一次
    /// 「额度已重置，可继续使用」通报。作为「配额用量告警」的从属子项，
    /// 主开关关闭时不生效。默认关（与现状到达重置时刻仅静默重新武装一致）。
    pub usage_reset_notify: bool,
    /// 终端窗口匹配严格度（第 7 波 terminal-match-rules）：开着时点击卡片
    /// 回跳只认已知终端/编辑器进程（内置名单 + [`terminal_extra_exes`] 补充
    /// 名单）拥有的窗口——记事本、浏览器标题碰巧带项目文件夹名不再误切。
    /// 默认关（与现状的宽松匹配完全一致）。
    pub terminal_strict_match: bool,
    /// 补充常用编辑器或终端程序名（第 7 波 terminal-match-rules）：内置名单
    /// （含 JetBrains 各家与 Warp）之外的小众终端、自带终端的编辑器在此登记
    /// 程序名（如 `idea64.exe`、`warp.exe`），与内置名单同一套匹配口径。
    /// 默认空（只有内置名单）。存盘前经 [`sanitize_exe_names`] 清洗。
    pub terminal_extra_exes: Vec<String>,
    /// 优先切回终端窗口的助手清单（第 7 波 agent-handoff-preference）：同时
    /// 具备桌面端与命令行版的助手（如 Codex，深链只会拉起桌面端）在此登记
    /// 后，点击卡片优先切回发起会话的终端窗口，找不到候选再走桌面端深链等
    /// 默认落点。默认空（全部「自动」＝桌面端直达，与现状完全一致）。
    /// 存盘前经 [`sanitize_agent_ids`] 清洗。
    pub terminal_first_agents: Vec<String>,
    /// 减弱弹窗与光晕动态效果（第 7 波 reduce-motion）：开着时提醒卡片不再
    /// 弹跳入场、不播脉冲光圈，细横条直接显现/消失，边缘光晕改为柔和常亮
    /// 不闪烁，全屏遮罩直接显现不做淡入缩放。对动画敏感、远程桌面掉帧的
    /// 场合用。默认关（保留全部现有动画，与现状完全一致）。
    pub reduce_motion: bool,
    /// 界面语言档（第 2 波多语言）：跟随系统语言（默认）/固定简中/繁中/英文。
    /// 老配置文件缺失本字段时按 serde default 自动落「跟随系统」，行为与
    /// 未做过语言设置的老用户完全一致。
    pub ui_language: UiLanguage,
}

/// 注意：`#[serde(default)]` 会让 serde 在**每次反序列化**时先构造一次 `Default`，
/// 包括设置页每一次保存（`save_settings` 收到的参数就是反序列化出来的）。
/// 所以这里绝不能做 I/O——早先的版本在 Default 里查注册表，每次点一下九宫格都要
/// 起一个 reg.exe 子进程，界面因此明显发顿。注册表查询统一挪到 load()。
impl Default for Settings {
    fn default() -> Self {
        Self {
            position: Position::BottomRight,
            sound: true,
            voice: true,
            voice_volume: 80,
            // 正常安装路径（agentbell-cli setup）默认会登记开机自启；真实状态由 load 校准。
            autostart: true,
            notify_errors: false,
            sound_file: None,
            voice_details: true,
            voice_scope: VoiceScope::All,
            voice_id: None,
            // 与此前写死的 SetRate(-1) 一致：略慢一档，中文听得更清楚。
            voice_rate: -1,
            // 播报格式默认「标准」＝现状拼装「助手名 + 事件话术 + 对话标题」；
            // 播报方式默认「依次念完」＝现状逐条排队——两个默认都与改动前
            // 的行为完全一致。
            voice_speech_format: VoiceSpeechFormat::Standard,
            voice_queue_mode: VoiceQueueMode::Sequential,
            sound_file_completed: None,
            sound_file_needs_input: None,
            sound_file_error: None,
            // 安静时段默认不开；开后的参考值 23:00–08:00。
            quiet_enabled: false,
            quiet_start_min: 23 * 60,
            quiet_end_min: 8 * 60,
            // 免打扰时段默认不开；开后的参考值 22:00–07:00。
            dnd_enabled: false,
            dnd_start_min: 22 * 60,
            dnd_end_min: 7 * 60,
            dnd_hide_cards: false,
            // 时段内重要例外默认关：免打扰时段内一律无声是现状，例外由用户显式打开。
            dnd_important_bypass: false,
            // 重呼是「强提醒」的核心承诺：第一次没听到，重要确认不该永远干等。
            realert: true,
            // 重呼节奏默认「标准」档，与原有写死的 30 秒/2 分钟/3 轮完全一致。
            realert_pace: RealertPace::Standard,
            // 停留时长沿用此前写死的 8 秒；待确认卡片默认常驻；普通级别默认弹完整卡片；
            // 细横条滑走时长沿用此前写死的 5 秒；主题默认跟随系统（现状行为）。
            auto_hide_secs: 8,
            needs_input_auto_hide: false,
            normal_style: NormalStyle::Card,
            bar_linger_secs: 5,
            ui_theme: UiTheme::FollowSystem,
            // 启动补发沿用原有写死的行为：重要全补、普通通报只补最近 1 小时。
            replay_mode: ReplayMode::Normal,
            notify_replay_window: NotifyReplayWindow::OneHour,
            // 卡片默认跟随鼠标（原有行为）；提示音默认不做额外衰减、跟随 Windows 音量，
            // 固定档的刻度取与语音音量一致的 80。
            card_screen: CardScreen::FollowMouse,
            sound_volume_mode: SoundVolumeMode::FollowSystem,
            sound_volume: 80,
            // 助手专属音默认一个都没有（都走全局）；助手提醒默认全开（不静音谁）。
            agent_sound_files: HashMap::new(),
            muted_agents: Vec::new(),
            // 全屏自动静音与「有人敲键盘时不出语音」都是锦上添花的可选设置，
            // 默认关：探不准的时候宁可照常响，也不让用户莫名听不到提醒。
            fullscreen_mute: false,
            // 全屏重要例外同样默认关：全屏一律无声是现状，例外由用户显式打开。
            fullscreen_important_bypass: false,
            presence_voice_suppress: false,
            presence_idle_mins: 3,
            // 常驻提醒指示默认只开托盘角标（现状行为不变）；光晕与胶囊是更重的
            // 两档，谁需要谁打开。
            indicator_tray_badge: true,
            indicator_edge_glow: false,
            indicator_capsule: false,
            // 胶囊停靠默认右下角（现状行为）。
            capsule_position: CapsulePosition::BottomRight,
            // 全屏遮罩是最后一级干预手段，默认关；超时档取中间的 5 分钟。
            mask_enabled: false,
            mask_timeout_mins: 5,
            // 提醒形式沿用现状：弹自绘卡片；同类提醒冷却默认关（5 秒连发合并不变）。
            alert_style: AlertStyle::Card,
            repeat_cooldown: RepeatCooldown::Off,
            // 连响报警阈值默认 5 次，与原有写死的阈值一致。
            rapid_repeat_threshold: 5,
            // 忙碌阈值与回到对话清卡都是「聪明时机」类可选增强，默认关：
            // 开着的行为改变提醒的出现与消失方式，让用户显式选择。
            small_task_skip: false,
            small_task_threshold_secs: 20,
            back_to_chat_clear: false,
            // 配额用量告警默认关（用户显式打开）；检查档取报告口径的默认 5 分钟；
            // 两档阈值默认 20/10（现状写死的值，行为不变）；窗口默认都盯（现状）。
            usage_alert: false,
            usage_poll_mins: 5,
            usage_tier1: 20,
            usage_tier2: 10,
            usage_scope: UsageWindowScope::All,
            // 自动识别终端窗口默认开：识别是「打开窗口」档的默认增强，
            // 认不准时会按现有规则退到目录，不会比现状更糟。
            auto_detect_terminal: true,
            // 点击卡片默认「打开对话」：与右下角跳转按钮的现状行为一致；
            // 「知道了」默认一次点击即清卡（现状），二次确认由用户显式打开。
            card_click_action: CardClickAction::Session,
            ack_double_click: false,
            // 历史留底默认开（现状）、保留 7 天、说明完整留底（现状）：
            // 三个新档的默认值都与改动前的行为完全一致。
            history_keep: true,
            history_keep_days: 7,
            history_message_truncate: HistoryMessageTruncate::Full,
            // 全局快捷键默认全部不启用、不绑定（本批）：一个键都不占，
            // 不装这套设置的用户行为与从前完全一致。
            hotkey_open_list: HotkeyBinding::default(),
            hotkey_toggle_pause: HotkeyBinding::default(),
            hotkey_toggle_mute: HotkeyBinding::default(),
            // 按提醒类型开关（第 1 波）：任务完成与普通通报默认都提醒（现状行为）；
            // 项目屏蔽默认空清单；「知道了」默认一次清空全部；重要卡挂着时后到
            // 提醒默认静音压住——四个默认都与改动前的行为完全一致。
            notify_completed: true,
            notify_notify: true,
            muted_projects: Vec::new(),
            ack_scope: AckScope::All,
            suppressed_alert: SuppressedAlertBehavior::KeepSilent,
            // 第 3 波两项：弹窗密度默认「标准」＝改动前写死的 380×178 现状尺寸；
            // 防窥模式默认关＝卡片完整显示正文与项目名的现状行为。
            card_density: CardDensity::Standard,
            privacy_hide_details: false,
            // 第 4 波：托盘左键默认「智能切换」＝改动前写死的判断
            // （待处理 2 条及以上开列表，否则显示最后一条），行为不变。
            tray_click_action: TrayClickAction::Smart,
            // 第 5 波四项：停顿间隔默认不停顿、重呼默认仅提示音、音色默认按轻重
            // 区分、快捷静音默认 30 分钟——四个默认都与改动前写死的行为完全一致。
            sound_voice_gap: SoundVoiceGap::None,
            realert_voice: RealertVoice::SoundOnly,
            beep_tone: BeepTone::ByLevel,
            quick_mute_mins: 30,
            // 第 6 波两项：关键词屏蔽默认空清单（不按词屏蔽＝现状）；配额重置
            // 恢复提醒默认关（到点仅静默重新武装＝现状）——两个默认都与改动前
            // 的行为完全一致。
            muted_keywords: Vec::new(),
            usage_reset_notify: false,
            // 第 7 波四项：严格匹配默认关（宽松匹配＝现状）、补充程序名默认空
            // （只有内置名单＝现状）、优先切终端清单默认空（全部自动＝桌面端
            // 直达＝现状）、减弱动画默认关（保留全部动画＝现状）——四个默认
            // 都与改动前的行为完全一致。
            terminal_strict_match: false,
            terminal_extra_exes: Vec::new(),
            terminal_first_agents: Vec::new(),
            reduce_motion: false,
            // 第 2 波多语言：默认「跟随系统语言」。Default 只落档位、不做系统
            // 探测（保持零耗时与无 I/O 的既有约定，见上方注释）；探测在取生效
            // 语言时进行并进程内缓存。
            ui_language: UiLanguage::Auto,
        }
    }
}

impl Settings {
    /// 提示音的播放音量（2.4）：固定档返回 Some(1–100)，跟随 Windows 档返回 None
    /// （播放端不做额外衰减）。仅自定义提示音使用；系统默认音没有音量旋钮，
    /// 下发了也无处生效。
    pub fn sound_volume_value(&self) -> Option<u8> {
        match self.sound_volume_mode {
            SoundVolumeMode::FollowSystem => None,
            SoundVolumeMode::Fixed => Some(self.sound_volume.clamp(1, 100)),
        }
    }
}

fn settings_path() -> PathBuf {
    agentbell_core::paths::data_dir().join("settings.json")
}

/// 读取设置；文件不存在或内容损坏时用默认值，绝不影响启动。
/// 开机自启是注册表里的真实状态：设置文件里没记过这一项（首次运行、旧版本文件、
/// 或文件损坏）时以注册表为准，避免界面显示与实际不符。
#[cfg(not(test))]
pub fn load() -> Settings {
    let raw = agentbell_core::history_stats::read_bounded_lossy(&settings_path(), 1024 * 1024);
    let parsed: Option<serde_json::Value> =
        raw.as_deref().and_then(|s| serde_json::from_str(s).ok());
    let mut settings: Settings = parsed
        .as_ref()
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let recorded = parsed
        .as_ref()
        .map(|v| v.get("autostart").is_some())
        .unwrap_or(false);
    if !recorded {
        settings.autostart = autostart::enabled();
    }
    settings.sanitize();
    settings
}

impl Settings {
    /// 统一校验并清洗边界、无效档位、受管音频路径与屏蔽列表（启动读取与保存生效共用）。
    pub fn sanitize(&mut self) {
        self.voice_volume = self.voice_volume.clamp(0, 100);
        self.voice_rate = self.voice_rate.clamp(-10, 10);
        self.sound_volume = self.sound_volume.clamp(1, 100);
        self.auto_hide_secs = clamp_auto_hide_secs(self.auto_hide_secs);
        self.presence_idle_mins = clamp_presence_idle_mins(self.presence_idle_mins);
        self.mask_timeout_mins = clamp_mask_timeout_mins(self.mask_timeout_mins);
        self.small_task_threshold_secs =
            clamp_small_task_threshold_secs(self.small_task_threshold_secs);
        self.usage_poll_mins = clamp_usage_poll_mins(self.usage_poll_mins);
        let (usage_tier1, usage_tier2) = clamp_usage_tiers(self.usage_tier1, self.usage_tier2);
        self.usage_tier1 = usage_tier1;
        self.usage_tier2 = usage_tier2;
        self.rapid_repeat_threshold = clamp_rapid_repeat_threshold(self.rapid_repeat_threshold);
        self.bar_linger_secs = clamp_bar_linger_secs(self.bar_linger_secs);
        self.history_keep_days = clamp_history_keep_days(self.history_keep_days);
        self.quick_mute_mins = clamp_quick_mute_mins(self.quick_mute_mins);
        for mins in [
            &mut self.quiet_start_min,
            &mut self.quiet_end_min,
            &mut self.dnd_start_min,
            &mut self.dnd_end_min,
        ] {
            *mins = (*mins).min(1439);
        }
        // 嗓音没选（或存了空串）都当「系统默认人声」处理。
        if self
            .voice_id
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
        {
            self.voice_id = None;
        }
        // 自定义提示音必须安全落在数据目录 sounds/ 内且真实存在；失效或越界路径回落系统默认音。
        for path in [
            &mut self.sound_file,
            &mut self.sound_file_completed,
            &mut self.sound_file_needs_input,
            &mut self.sound_file_error,
        ] {
            if let Some(p) = path.as_deref() {
                if !crate::sound::is_managed_sound_path(p) {
                    *path = None;
                }
            }
        }
        let mut clean_agent_sounds = std::collections::HashMap::new();
        for (agent, path) in std::mem::take(&mut self.agent_sound_files) {
            let key = agent.trim().to_ascii_lowercase();
            if !key.is_empty() && crate::sound::is_managed_sound_path(&path) {
                clean_agent_sounds.insert(key, path);
            }
        }
        self.agent_sound_files = clean_agent_sounds;

        let mut projects: Vec<String> = self
            .muted_projects
            .iter()
            .map(|p| normalize_dir_path(p))
            .filter(|p| !p.is_empty())
            .collect();
        projects.sort();
        projects.dedup();
        self.muted_projects = projects;

        self.muted_agents = sanitize_agent_ids(std::mem::take(&mut self.muted_agents));
        self.muted_keywords = sanitize_muted_keywords(std::mem::take(&mut self.muted_keywords));
        self.terminal_extra_exes =
            sanitize_exe_names(std::mem::take(&mut self.terminal_extra_exes));
        self.terminal_first_agents =
            sanitize_agent_ids(std::mem::take(&mut self.terminal_first_agents));
    }

    pub fn save(&self) {
        if let Err(e) = agentbell_core::paths::ensure_dirs() {
            crate::pipe::log(&format!("settings ensure_dirs failed: {e}"));
            return;
        }
        match serde_json::to_string_pretty(self) {
            Ok(json) => {
                if let Err(e) =
                    agentbell_core::util::atomic_write(&settings_path(), json.as_bytes())
                {
                    crate::pipe::log(&format!("settings atomic_write failed: {e}"));
                }
            }
            Err(e) => crate::pipe::log(&format!("settings serialize failed: {e}")),
        }
    }
}

enum SaveMsg {
    Write(Box<Settings>),
    Flush(mpsc::Sender<()>),
}

/// 后台写盘：设置页连点时只落最后一版，主线程不碰磁盘。
/// 连续改动（例如拖音量、快速点九宫格）会合并成一次写入。
static WRITER: OnceLock<mpsc::Sender<SaveMsg>> = OnceLock::new();

fn writer_tx() -> &'static mpsc::Sender<SaveMsg> {
    WRITER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<SaveMsg>();
        std::thread::spawn(move || {
            while let Ok(msg) = rx.recv() {
                match msg {
                    SaveMsg::Write(mut latest) => {
                        let mut flushers = Vec::new();
                        while let Ok(next) = rx.try_recv() {
                            match next {
                                SaveMsg::Write(newer) => latest = newer,
                                SaveMsg::Flush(done) => flushers.push(done),
                            }
                        }
                        latest.save();
                        for done in flushers {
                            let _ = done.send(());
                        }
                    }
                    SaveMsg::Flush(done) => {
                        let _ = done.send(());
                    }
                }
            }
        });
        tx
    })
}

pub fn save_async(settings: Settings) {
    let _ = writer_tx().send(SaveMsg::Write(Box::new(settings)));
}

/// 退出前等待尚未落盘的设置写入完成，避免关机或退出瞬间丢配置。
pub fn flush_pending_saves() {
    let Some(tx) = WRITER.get() else {
        return;
    };
    let (done_tx, done_rx) = mpsc::channel();
    if tx.send(SaveMsg::Flush(done_tx)).is_ok() {
        let _ = done_rx.recv_timeout(Duration::from_secs(3));
    }
}

/// 串行化设置修改（保存 / 导入 / 恢复默认），防止并发交错导致旧快照覆盖新值。
fn settings_mutation_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: OnceLock<std::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

fn settings_value_with_langs(snapshot: &Settings) -> serde_json::Value {
    let system = crate::lang::system_lang();
    let effective = snapshot.ui_language.resolve(system);
    let mut value = serde_json::to_value(snapshot).unwrap_or(serde_json::Value::Null);
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "effective_language".into(),
            serde_json::Value::String(effective.code().to_string()),
        );
        object.insert(
            "system_language".into(),
            serde_json::Value::String(system.code().to_string()),
        );
    }
    value
}

fn prune_unused_sounds(settings: &Settings) {
    let mut refs = std::collections::HashSet::new();
    for p in [
        settings.sound_file.as_deref(),
        settings.sound_file_completed.as_deref(),
        settings.sound_file_needs_input.as_deref(),
        settings.sound_file_error.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        refs.insert(PathBuf::from(p));
    }
    for p in settings.agent_sound_files.values() {
        refs.insert(PathBuf::from(p));
    }
    crate::sound::prune_unreferenced(&refs);
}

// ---------------- 文件选择框（第 8 波导入导出共用） ----------------
// 保存框与打开框走同一套系统对话框接口（与自定义提示音的选文件框同源），
// 都要求单线程套间：单开一个线程最省事，也不会碰到界面线程已初始化的
// 多线程套间。用户点「取消」返回 Ok(None)，是正常操作不是故障。

#[cfg(windows)]
mod filedlg {
    use agentbell_core::i18n::{t, t1, Key, Lang};
    use std::path::PathBuf;
    use std::sync::mpsc;

    /// 弹系统「另存为」框：`default_name` 是预填的文件名（含扩展名），
    /// `default_ext` 用于用户没写后缀时自动补上；`filter` 决定文件类型
    /// 筛选器（JSON / CSV），名字按当前语言现场翻译——此前保存框一律挂
    /// JSON 筛选器，导出 CSV 时用户按「CSV 文件」找不到刚存的文件，本波修正。
    pub fn save_file(
        lang: Lang,
        title: &str,
        default_name: &str,
        default_ext: &str,
        filter: Key,
    ) -> Result<Option<PathBuf>, String> {
        let title = title.to_string();
        let default_name = default_name.to_string();
        let default_ext = default_ext.to_string();
        run_in_sta(lang, move || {
            show_save_dialog(lang, &title, &default_name, &default_ext, filter)
        })
    }

    /// 弹系统「打开」框，只认 JSON 文件（导入设置用）。选中返回完整路径。
    pub fn open_json(lang: Lang, title: &str) -> Result<Option<PathBuf>, String> {
        let title = title.to_string();
        run_in_sta(lang, move || show_open_dialog(lang, &title))
    }

    /// 单开线程走单线程套间跑一次对话框；起线程与收结果两步的报错按当前
    /// 语言出文案。
    fn run_in_sta<T: Send + 'static>(
        lang: Lang,
        job: impl FnOnce() -> Result<Option<T>, String> + Send + 'static,
    ) -> Result<Option<T>, String> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("agentbell-file-dialog".into())
            .spawn(move || {
                let _ = tx.send(job());
            })
            .map_err(|e| t1(Key::DlgOpenGenericFailed, lang, &e.to_string()))?;
        rx.recv()
            .map_err(|e| t1(Key::DlgCrashed, lang, &e.to_string()))?
    }

    fn show_save_dialog(
        lang: Lang,
        title: &str,
        default_name: &str,
        default_ext: &str,
        filter: Key,
    ) -> Result<Option<PathBuf>, String> {
        use windows::core::HSTRING;
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED,
        };
        use windows::Win32::UI::Shell::{FileSaveDialog, IFileSaveDialog, SIGDN_FILESYSPATH};

        // 用户点「取消」时 Show 返回 0x800704C7（用户取消），不是故障。
        const CANCELLED: i32 = 0x8007_04C7u32 as i32;

        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let should_uninit = hr.0 == 0 || hr.0 == 1;
            let result = (|| -> Result<Option<PathBuf>, String> {
                let dialog: IFileSaveDialog =
                    CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)
                        .map_err(|e| t1(Key::DlgSaveFailed, lang, &e.to_string()))?;
                let (filter_name, filter_spec) = filters_for(lang, filter);
                let filters = [windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC {
                    pszName: windows::core::PCWSTR(filter_name.as_ptr()),
                    pszSpec: filter_spec,
                }];
                let title = HSTRING::from(title);
                let name = HSTRING::from(default_name);
                let ext = HSTRING::from(default_ext);
                {
                    let _ = dialog.SetFileTypes(&filters);
                    let _ = dialog.SetFileName(&name);
                    let _ = dialog.SetDefaultExtension(&ext);
                    let _ = dialog.SetTitle(&title);
                    if let Err(err) = dialog.Show(None) {
                        if err.code().0 == CANCELLED {
                            return Ok(None);
                        }
                        return Err(t1(Key::DlgSaveShowError, lang, &err.to_string()));
                    }
                    let item = dialog
                        .GetResult()
                        .map_err(|e| t1(Key::DlgSaveGetResultFailed, lang, &e.to_string()))?;
                    let raw = item
                        .GetDisplayName(SIGDN_FILESYSPATH)
                        .map_err(|e| t1(Key::DlgGetPathFailed, lang, &e.to_string()))?;
                    let path = raw
                        .to_string()
                        .map_err(|_| t(Key::DlgPathNotUnicode, lang).to_string());
                    // GetDisplayName 分配的内存归调用方释放。
                    CoTaskMemFree(Some(raw.0 as *const core::ffi::c_void));
                    Ok(Some(PathBuf::from(path?)))
                }
            })();
            if should_uninit {
                CoUninitialize();
            }
            result
        }
    }

    fn show_open_dialog(lang: Lang, title: &str) -> Result<Option<PathBuf>, String> {
        use windows::core::HSTRING;
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED,
        };
        use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
        use windows::Win32::UI::Shell::{
            FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
            FOS_PATHMUSTEXIST, SIGDN_FILESYSPATH,
        };

        const CANCELLED: i32 = 0x8007_04C7u32 as i32;

        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let should_uninit = hr.0 == 0 || hr.0 == 1;
            let result = (|| -> Result<Option<PathBuf>, String> {
                let dialog: IFileOpenDialog =
                    CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
                        .map_err(|e| t1(Key::DlgPickFailed, lang, &e.to_string()))?;
                let (filter_name, filter_spec) = filters_for(lang, Key::FilterJson);
                let filters = [COMDLG_FILTERSPEC {
                    pszName: windows::core::PCWSTR(filter_name.as_ptr()),
                    pszSpec: filter_spec,
                }];
                let title = HSTRING::from(title);
                {
                    let _ = dialog.SetFileTypes(&filters);
                    if let Ok(options) = dialog.GetOptions() {
                        let _ = dialog.SetOptions(
                            options | FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST | FOS_FORCEFILESYSTEM,
                        );
                    }
                    let _ = dialog.SetTitle(&title);
                    if let Err(err) = dialog.Show(None) {
                        if err.code().0 == CANCELLED {
                            return Ok(None);
                        }
                        return Err(t1(Key::DlgPickShowError, lang, &err.to_string()));
                    }
                    let item = dialog
                        .GetResult()
                        .map_err(|e| t1(Key::DlgGetFileFailed, lang, &e.to_string()))?;
                    let raw = item
                        .GetDisplayName(SIGDN_FILESYSPATH)
                        .map_err(|e| t1(Key::DlgGetPathFailed, lang, &e.to_string()))?;
                    let path = raw
                        .to_string()
                        .map_err(|_| t(Key::DlgPathNotUnicode, lang).to_string());
                    CoTaskMemFree(Some(raw.0 as *const core::ffi::c_void));
                    Ok(Some(PathBuf::from(path?)))
                }
            })();
            if should_uninit {
                CoUninitialize();
            }
            result
        }
    }

    /// 按语言与文件类型组一个筛选器（名字 + 通配）：名字按当前语言现场
    /// 翻译（HSTRING 交给调用点持有，活得过整次对话框调用），通配固定用
    /// windows 的 w! 常量（自带结束符）。此前保存框一律挂 JSON 筛选器，
    /// 导出 CSV 时用户按「CSV 文件」找不到刚存的文件，本波修正。
    fn filters_for(lang: Lang, filter: Key) -> (windows::core::HSTRING, windows::core::PCWSTR) {
        let name = windows::core::HSTRING::from(t(filter, lang));
        let spec = match filter {
            Key::FilterCsv => windows::core::w!("*.csv"),
            Key::FilterMarkdown => windows::core::w!("*.md"),
            _ => windows::core::w!("*.json"),
        };
        (name, spec)
    }
}

#[cfg(not(windows))]
mod filedlg {
    use agentbell_core::i18n::{t, Key, Lang};
    use std::path::PathBuf;

    pub fn save_file(
        lang: Lang,
        _title: &str,
        _name: &str,
        _ext: &str,
        _filter: Key,
    ) -> Result<Option<PathBuf>, String> {
        Err(t(Key::DlgUnsupportedPlatform, lang).to_string())
    }

    pub fn open_json(lang: Lang, _title: &str) -> Result<Option<PathBuf>, String> {
        Err(t(Key::DlgUnsupportedPlatform, lang).to_string())
    }
}

// ---------------- 设置的导出与导入（第 8 波 settings-import-export） ----------------

/// 设置声明里「认得出」的全部字段名（导入校验用，启动后首次调用时从
/// 声明自身序列化得来并缓存）：设置允许缺字段取默认、多字段被忽略——
/// 这是旧版文件兼容的正当行为；但整份 JSON 里一个设置字段都认不出时，
/// 说明根本不是 AgentBell 的设置（选错文件），必须拦下。清单从
/// `Settings::default()` 序列化的键集合自动得来，以后加设置字段自动
/// 跟随，不需要另维护一份名单。
fn known_setting_keys() -> &'static std::collections::HashSet<String> {
    static KEYS: OnceLock<std::collections::HashSet<String>> = OnceLock::new();
    KEYS.get_or_init(|| {
        serde_json::to_value(Settings::default())
            .ok()
            .and_then(|value| value.as_object().cloned())
            .map(|object| object.into_iter().map(|(key, _)| key).collect())
            .unwrap_or_default()
    })
}

/// 校验一段导入文件内容是不是 AgentBell 的设置（纯逻辑，供自动检查）：
/// JSON 本身解析不了、内容不是配置对象、或整份文件里认不出任何一个设置
/// 字段（空对象、全是别的软件的配置项——多半是选错了文件），都明确报
/// 「不是 AgentBell 的设置」；字段值改乱（例如档位值对不上任何一档）报
/// 「文件内容不是 AgentBell 的设置」。报错文案按当前语言（第 2 波三语）。
/// 导入绝不静默退回默认，与启动读取的兜底路数刻意不同：用户挑好了文件
/// 就是要它生效，悄悄换成默认值等于导入了个寂寞还骗人成功。三道检查
/// 缺一不可——设置声明允许缺字段取默认、多余字段被忽略，所以光靠解析
/// 本身拦不住「选错文件全量重置」。
pub fn parse_imported(raw: &str, lang: agentbell_core::i18n::Lang) -> Result<Settings, String> {
    use agentbell_core::i18n::{t, t1, Key};
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| t1(Key::ImportNotJson, lang, &e.to_string()))?;
    let object = value
        .as_object()
        .ok_or_else(|| t(Key::ImportNotSettings, lang).to_string())?;
    if !object.keys().any(|key| known_setting_keys().contains(key)) {
        return Err(t(Key::ImportNoKnownKeys, lang).to_string());
    }
    serde_json::from_value(value).map_err(|e| t1(Key::ImportInvalidValue, lang, &e.to_string()))
}

/// 导入设置在落地生效前的修正（纯逻辑，供自动检查）：
/// 1. 开机自启不随导入改动——自启登记的是本机后台程序的路径，随文件搬来
///    搬去既无意义又有改坏注册表的风险，明确保持本机现状；
/// 2. 朗读人声是本机标识：导入的标识本机找不到时退回系统默认人声；本机
///    人声列表拿不到（枚举失败、非 Windows）时不动原值，交给播放端按
///    现有路数退回。音频路径不必在这里处理：保存生效流程
///    （[`apply_settings`]）本就会把失效的副本路径清掉、回系统默认音。
pub fn prepare_imported(
    mut imported: Settings,
    machine_autostart: bool,
    machine_voice_ids: &[String],
) -> Settings {
    imported.autostart = machine_autostart;
    if !machine_voice_ids.is_empty() {
        let known = imported
            .voice_id
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        if known.is_empty() || !machine_voice_ids.contains(&known) {
            imported.voice_id = None;
        }
    }
    imported
}

/// 导出当前生效的设置：弹保存框选位置（对话框标题与 JSON 筛选器按当前
/// 语言），把与数据目录 settings.json 同构的 JSON 写进去（这份文件既能再
/// 导入，也能当普通设置文件手动放回数据目录用）。用户取消返回 None；
/// 写盘失败带原因报错（报错按当前语言）。
#[tauri::command]
pub async fn export_settings(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<Option<String>, String> {
    crate::win::require_settings_window(&window)?;
    use agentbell_core::i18n::{t, t1, Key};
    let lang = state.effective_language();
    let snapshot = crate::state::lock_or_recover(&state.settings).clone();
    let json = serde_json::to_string_pretty(&snapshot)
        .map_err(|e| t1(Key::ExportTidyFailed, lang, &e.to_string()))?;
    let name = format!(
        "agentbell-settings-{}.json",
        chrono::Local::now().format("%Y%m%d")
    );
    let saved = tauri::async_runtime::spawn_blocking(move || -> Result<Option<PathBuf>, String> {
        let Some(path) = filedlg::save_file(
            lang,
            t(Key::DlgTitleExportSettings, lang),
            &name,
            "json",
            Key::FilterJson,
        )?
        else {
            return Ok(None);
        };
        agentbell_core::util::atomic_write(&path, json.as_bytes())
            .map_err(|e| t1(Key::WriteFailed, lang, &e.to_string()))?;
        Ok(Some(path))
    })
    .await
    .map_err(|e| t1(Key::ExportBoxError, lang, &e.to_string()))??;
    let Some(path) = saved else {
        return Ok(None);
    };
    crate::pipe::log(&format!("settings exported path={}", path.display()));
    Ok(Some(path.to_string_lossy().into_owned()))
}

fn read_bounded_utf8(
    path: &std::path::Path,
    max_bytes: u64,
    lang: agentbell_core::i18n::Lang,
) -> Result<String, String> {
    use agentbell_core::i18n::{t1, Key};
    agentbell_core::util::read_bounded_string(path, max_bytes)
        .map_err(|e| t1(Key::ImportReadFailed, lang, &e.to_string()))
}

/// 导入设置文件：选中后先校验（语法与字段），不合格明确报错且当前设置
/// 原样不动；合格则做导入修正（自启保持本机现状、本机没有的人声与失效的
/// 音频路径回系统默认）后走与手动保存同一套生效流程，立即生效并落盘。
/// 返回生效后的完整设置供界面整页重画；用户取消返回 None。
#[tauri::command]
pub async fn import_settings(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<Option<serde_json::Value>, String> {
    crate::win::require_settings_window(&window)?;
    use agentbell_core::i18n::{t, t1, Key};
    const MAX_IMPORT_BYTES: u64 = 1024 * 1024;
    let lang = state.effective_language();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        filedlg::open_json(lang, t(Key::DlgTitleImportSettings, lang))
    })
    .await
    .map_err(|e| t1(Key::PickBoxError, lang, &e.to_string()))??;
    let Some(path) = picked else {
        return Ok(None);
    };
    let read_path = path.clone();
    let raw = tauri::async_runtime::spawn_blocking(move || -> Result<String, String> {
        read_bounded_utf8(&read_path, MAX_IMPORT_BYTES, lang)
    })
    .await
    .map_err(|e| t1(Key::PickBoxError, lang, &e.to_string()))??;
    let imported = parse_imported(&raw, lang)?;
    let voices = tauri::async_runtime::spawn_blocking(|| {
        crate::audio::list_supported_voices()
            .into_iter()
            .map(|v| v.id)
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    let applied = {
        let _guard = crate::state::lock_or_recover(settings_mutation_lock());
        let current = crate::state::lock_or_recover(&state.settings).clone();
        let next = prepare_imported(imported, current.autostart, &voices);
        apply_settings(state.inner().as_ref(), &current, next)?;
        crate::state::lock_or_recover(&state.settings).clone()
    };
    prune_unused_sounds(&applied);
    crate::pipe::log(&format!("settings imported path={}", path.display()));
    Ok(Some(settings_value_with_langs(&applied)))
}

// ---------------- 设置窗口用的命令 ----------------

/// 主界面（设置窗口）读取设置：完整设置对象外加当前生效语言与系统语言。
#[tauri::command]
pub fn get_settings(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<serde_json::Value, String> {
    crate::win::require_settings_window(&window)?;
    let snapshot = crate::state::lock_or_recover(&state.settings).clone();
    Ok(settings_value_with_langs(&snapshot))
}

/// 设置页「出现屏幕」行的显隐依据（2.3）：本机接了几块屏。
/// 只有一块屏时该行整行隐藏——落点没有选择的意义，查询失败也按单屏处理。
#[derive(Debug, Serialize)]
pub struct ScreenSetup {
    /// 接了两块及以上的屏才提供「出现屏幕」选择。
    pub multi_monitor: bool,
}

#[tauri::command]
pub fn screen_setup(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
) -> Result<ScreenSetup, String> {
    crate::win::require_settings_window(&window)?;
    let count = app
        .available_monitors()
        .map(|monitors| monitors.len())
        .unwrap_or(1);
    Ok(ScreenSetup {
        multi_monitor: count > 1,
    })
}

/// 设置页「接入过的助手」一行（3.4 专属提示音 / 2.7 按助手开关）的数据。
#[derive(Debug, Serialize)]
pub struct AgentInfo {
    /// 助手标识（事件里的 agent 字段）。
    pub id: String,
    /// 界面显示名（core 的助手名称对照）。
    pub name: String,
}

/// 合并「历史留底里出现过的助手」与「设置里仍留有配置的助手」（纯逻辑，
/// 测试覆盖）：只认已登记的助手标识（MCP 自报的杂散标识即使混进旧配置也
/// 不出现），合并去重后按已知名单顺序返回，行序稳定。「清空历史记录」
/// （第 4 波）清掉留底后，设置里留存的屏蔽助手与专属提示音登记仍靠这里
/// 列出来，用户才有地方取消。
pub(crate) fn merge_known_agents(
    history_seen: Vec<String>,
    settings_ids: Vec<String>,
) -> Vec<String> {
    let known = agentbell_core::event::known_agent_ids();
    let mut ids = history_seen;
    for id in settings_ids {
        if known.contains(&id.as_str()) && !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids.sort_by_key(|id| {
        known
            .iter()
            .position(|known_id| *known_id == id.as_str())
            .unwrap_or(usize::MAX)
    });
    ids
}

/// 实际接入过的助手：历史留底里出现过的助手标识（判定口径见
/// `history::agents_seen`——装了但没发来过事件的不算，发来过的永远在列），
/// 再并上设置里仍留有配置的助手（按助手屏蔽清单与专属提示音登记表）——
/// 「清空历史记录」（第 4 波）清掉留底后，这些配置仍要在设置页列得出来，
/// 用户才有地方取消屏蔽或摘掉专属音。合并按已知名单顺序去重，行序稳定。
/// 没接入过任何助手时返回空列表，设置页整块只留「运行出错时弹卡片」开关。
#[tauri::command]
pub async fn connected_agents(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<Vec<AgentInfo>, String> {
    crate::win::require_settings_window(&window)?;
    // 历史留底路径走 state.history_file：自动检查把它指到临时文件即可隔离，
    // 不读真实历史。
    let path = crate::state::lock_or_recover(&state.history_file).clone();
    let lang = state.effective_language();
    let extra: Vec<String> = {
        let settings = crate::state::lock_or_recover(&state.settings);
        let mut extra = settings.muted_agents.clone();
        extra.extend(settings.agent_sound_files.keys().cloned());
        extra
    };
    let seen = tauri::async_runtime::spawn_blocking(move || crate::history::agents_seen(&path))
        .await
        .unwrap_or_default();
    Ok(merge_known_agents(seen, extra)
        .into_iter()
        .map(|id| AgentInfo {
            name: agentbell_core::i18n::translate_agent_name(
                lang,
                agentbell_core::event::agent_display_name(&id),
            ),
            id,
        })
        .collect())
}

/// 设置页「接入过的项目」一行（第 1 波按项目目录屏蔽）的数据。
#[derive(Debug, Serialize)]
pub struct ProjectInfo {
    /// 项目目录（事件载荷与历史留底里的工作目录 cwd）。
    pub cwd: String,
    /// 界面显示名（末级目录名）。
    pub name: String,
}

/// 实际出现过的项目目录（第 1 波按项目目录屏蔽的快捷开关数据）：历史留底里
/// 出现过的 cwd，再并上清单里仍被屏蔽、但历史中已不见的目录——已屏蔽的项目
/// 即使历史清空也留在列表里，随时可以恢复。合并按归一化去重
/// （见 [`merge_project_dirs`]），同一目录只出一行。一个都没有时返回空列表，
/// 设置页整块不出现。
#[tauri::command]
pub async fn connected_projects(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<Vec<ProjectInfo>, String> {
    crate::win::require_settings_window(&window)?;
    // 历史留底路径走 state.history_file：自动检查把它指到临时文件即可隔离，
    // 不读真实历史。
    let path = crate::state::lock_or_recover(&state.history_file).clone();
    let muted = crate::state::lock_or_recover(&state.settings)
        .muted_projects
        .clone();
    let seen = tauri::async_runtime::spawn_blocking(move || crate::history::projects_seen(&path))
        .await
        .unwrap_or_default();
    let cwds = merge_project_dirs(seen, muted);
    Ok(cwds
        .into_iter()
        .map(|cwd| ProjectInfo {
            name: agentbell_core::util::project_name(&cwd),
            cwd,
        })
        .collect())
}

/// 「普通提醒停留时长」只认这几档（2.1）：5/8/15/30 秒，0 表示不自动收起。
/// 设置页分段按钮只会送出这几档；手改设置文件等旁路送来别的值时回到默认 8 秒。
fn clamp_auto_hide_secs(secs: u32) -> u32 {
    match secs {
        0 | 5 | 8 | 15 | 30 => secs,
        _ => 8,
    }
}

/// 「有人敲键盘时不出语音」的离席阈值只认这几档（1.3-2）：1/3/5/10 分钟。
/// 设置页分段按钮只会送出这几档；手改设置文件等旁路送来别的值时回到默认 3 分钟。
fn clamp_presence_idle_mins(mins: u32) -> u32 {
    match mins {
        1 | 3 | 5 | 10 => mins,
        _ => 3,
    }
}

/// 「超时全屏提醒」的分钟档只认这几档（4.7）：3/5/10 分钟。
/// 设置页分段按钮只会送出这几档；手改设置文件等旁路送来别的值时回到默认 5 分钟。
fn clamp_mask_timeout_mins(mins: u32) -> u32 {
    match mins {
        3 | 5 | 10 => mins,
        _ => 5,
    }
}

/// 「小任务不弹卡」的忙碌阈值档只认这几档（1.3 第 1 条）：10/20/60 秒。
/// 设置页分段按钮只会送出这几档；手改设置文件等旁路送来别的值时回到默认 20 秒
/// （与报告口径的竞品默认一致）。
fn clamp_small_task_threshold_secs(secs: u32) -> u32 {
    match secs {
        10 | 20 | 60 => secs,
        _ => 20,
    }
}

/// 「配额用量告警」的检查间隔档只认这几档（1.3 第 5 条）：5/15/30 分钟。
/// 设置页分段按钮只会送出这几档；手改设置文件等旁路送来别的值时回到默认 5 分钟。
fn clamp_usage_poll_mins(mins: u32) -> u32 {
    match mins {
        5 | 15 | 30 => mins,
        _ => 5,
    }
}

/// 「配额用量告警」的两档阈值（本次任务 1）：各认 5–50 的整数，
/// 第二档必须低于第一档。界外的值各自回落默认（20/10，现状写死的阈值）；
/// 第二档回落 10 之后若仍压不住「低于第一档」（第一档被填成 5–10 的极端值），
/// 整对一起回到默认 20/10，保证「5 ≤ 第二档 < 第一档 ≤ 50」永远成立。
/// 返回 (第一档, 第二档)。
fn clamp_usage_tiers(tier1: u32, tier2: u32) -> (u32, u32) {
    let tier1 = if (5..=50).contains(&tier1) { tier1 } else { 20 };
    let tier2 = if (5..=50).contains(&tier2) && tier2 < tier1 {
        tier2
    } else {
        10
    };
    if tier2 >= tier1 {
        return (20, 10);
    }
    (tier1, tier2)
}

/// 「连响报警」的阈值档只认这几档（本次任务 4）：3/5/10 次。
/// 设置页分段按钮只会送出这几档；手改设置文件等旁路送来别的值时回到默认 5 次
/// （与原有写死的阈值一致）。
fn clamp_rapid_repeat_threshold(count: u32) -> u32 {
    match count {
        3 | 5 | 10 => count,
        _ => 5,
    }
}

/// 「横条停留」的秒数档只认这几档（形态细节 1）：3/5/8 秒。
/// 设置页分段按钮只会送出这几档；手改设置文件等旁路送来别的值时回到默认 5 秒
/// （与原有写死的细横条滑走时长一致）。
fn clamp_bar_linger_secs(secs: u32) -> u32 {
    match secs {
        3 | 5 | 8 => secs,
        _ => 5,
    }
}

/// 「历史保留天数」只认这几档（本次任务 1）：3/7/30 天。
/// 设置页分段按钮只会送出这几档；手改设置文件等旁路送来别的值时回到默认 7 天。
fn clamp_history_keep_days(days: u32) -> u32 {
    match days {
        3 | 7 | 30 => days,
        _ => 7,
    }
}

/// 「快捷静音默认时长」只认这几档（第 5 波 quick-mute-duration）：
/// 15/30/60/120 分钟。设置页分段按钮只会送出这几档；手改设置文件等旁路
/// 送来别的值时回到默认 30 分钟（与原有写死的静音时长一致）。
/// 保存与无参静音切换（state::toggle_mute）共用同一套口径。
pub fn clamp_quick_mute_mins(mins: u32) -> u32 {
    match mins {
        15 | 30 | 60 | 120 => mins,
        _ => 30,
    }
}

impl HistoryMessageTruncate {
    /// 留底说明按当前档收紧（本次任务 2）：完整原样返回；100/50 字按字符数
    /// 截前缀（中英文都按字数算，不按字节）；只留类型则说明清空——
    /// 提醒类型仍由记录里的类型字段保留，历史回看仍看得出是什么类型的提醒。
    pub fn apply_to_message(self, message: &str) -> String {
        match self {
            Self::Full => message.to_string(),
            Self::Chars100 => message.chars().take(100).collect(),
            Self::Chars50 => message.chars().take(50).collect(),
            Self::TypeOnly => String::new(),
        }
    }
}

/// 设置页每次改动都会带上完整设置调用一次；立即生效，磁盘写入交给后台线程。
/// position、card_screen、capsule_position、ui_theme、card_density 都是封闭枚举，
/// 收到即代表取值合法，音量与各固定档再做一次范围钳制。
/// 开机自启只在开关变化时动注册表（子进程约 10–30ms），失败就报错且不改内存与磁盘。
/// 换了位置或落点屏幕时顺手把已经挂着的卡片挪过去；换了胶囊位置同样把胶囊
/// 挪到新角落；换了提醒界面主题则把新档推给三个自绘页面；换了弹窗密度把新档
/// 推给卡片页面——切换后马上能看到效果。
#[tauri::command]
pub fn save_settings(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    settings: Settings,
) -> Result<(), String> {
    crate::win::require_settings_window(&window)?;
    let started = Instant::now();
    let applied = {
        let _guard = crate::state::lock_or_recover(settings_mutation_lock());
        let previous = crate::state::lock_or_recover(&state.settings).clone();
        apply_settings(state.inner().as_ref(), &previous, settings)?;
        crate::state::lock_or_recover(&state.settings).clone()
    };
    prune_unused_sounds(&applied);
    let elapsed = started.elapsed();
    if elapsed > Duration::from_millis(50) {
        crate::pipe::log(&format!("save_settings slow {}ms", elapsed.as_millis()));
    }
    Ok(())
}

/// 把一份新设置完整落到位（保存与恢复默认共用，第 4 波抽出）：数值校验回档、
/// 提示音路径失效清理、屏蔽目录归一化、开机自启差异登记，以及位置、常驻指示、
/// 主题、快捷键、弹窗密度这些「改完立刻生效」的联动，最后后台写盘。
fn apply_settings(state: &AppState, previous: &Settings, mut next: Settings) -> Result<(), String> {
    next.sanitize();

    if next.autostart != previous.autostart {
        let result = if next.autostart {
            autostart::enable()
        } else {
            autostart::disable()
        };
        // 失败原因按当前语言出文案（系统原文原样透传），且不改内存与磁盘。
        let lang = state.effective_language();
        result.map_err(|failure| autostart_error_text(failure, lang))?;
    }

    let position_changed = next.position != previous.position;
    let screen_changed = next.card_screen != previous.card_screen;
    let tray_badge_changed = next.indicator_tray_badge != previous.indicator_tray_badge;
    let indicators_changed = tray_badge_changed
        || next.indicator_edge_glow != previous.indicator_edge_glow
        || next.indicator_capsule != previous.indicator_capsule;
    let capsule_pos_changed = next.capsule_position != previous.capsule_position;
    let theme_changed = next.ui_theme != previous.ui_theme;
    let hotkeys_changed = next.hotkey_open_list != previous.hotkey_open_list
        || next.hotkey_toggle_pause != previous.hotkey_toggle_pause
        || next.hotkey_toggle_mute != previous.hotkey_toggle_mute;
    let density_changed = next.card_density != previous.card_density;
    let reduce_motion_changed = next.reduce_motion != previous.reduce_motion;
    let privacy_changed = next.privacy_hide_details != previous.privacy_hide_details
        || next.muted_agents != previous.muted_agents
        || next.muted_projects != previous.muted_projects
        || next.muted_keywords != previous.muted_keywords;
    let quota_changed = next.usage_alert != previous.usage_alert
        || next.usage_poll_mins != previous.usage_poll_mins
        || next.usage_tier1 != previous.usage_tier1
        || next.usage_tier2 != previous.usage_tier2
        || next.usage_scope != previous.usage_scope
        || next.usage_reset_notify != previous.usage_reset_notify;
    let language_changed = next.ui_language != previous.ui_language;
    *crate::state::lock_or_recover(&state.settings) = next.clone();
    if position_changed || screen_changed {
        crate::win::reanchor_card(state);
    }
    if tray_badge_changed {
        state.refresh_indicators();
    } else if indicators_changed || capsule_pos_changed {
        crate::indicators::sync(state);
    }
    if theme_changed {
        crate::win::apply_ui_theme(state);
    }
    if hotkeys_changed {
        state.sync_hotkeys();
    }
    if density_changed {
        crate::win::apply_card_density(state);
    }
    if reduce_motion_changed {
        crate::win::apply_reduce_motion(state);
    }
    if privacy_changed {
        crate::win::main_refresh(state, "privacy");
    }
    if quota_changed {
        state.quota_notify.notify_one();
    }
    if language_changed {
        crate::win::apply_language(state);
    }
    save_async(next);
    Ok(())
}

/// 设置页「恢复默认设置」（第 4 波 settings-reset-defaults）：全部配置恢复为
/// 出厂默认值并立即同步生效，走与手动保存完全一致的生效流程。
#[tauri::command]
pub fn reset_settings(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<serde_json::Value, String> {
    crate::win::require_settings_window(&window)?;
    let applied = {
        let _guard = crate::state::lock_or_recover(settings_mutation_lock());
        let previous = crate::state::lock_or_recover(&state.settings).clone();
        let defaults = Settings::default();
        apply_settings(state.inner().as_ref(), &previous, defaults)?;
        crate::state::lock_or_recover(&state.settings).clone()
    };
    prune_unused_sounds(&applied);
    crate::pipe::log("settings reset to defaults");
    Ok(settings_value_with_langs(&applied))
}

/// 设置页「清空历史记录」（第 4 波 history-clear）：安全清空留底文件内容，
/// 返回清掉的条数。
#[tauri::command]
pub fn clear_history(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<usize, String> {
    crate::win::require_settings_window(&window)?;
    Ok(state.history_clear())
}

/// 设置页「导出历史记录 · CSV 表格」（第 8 波 history-export）：读全量留底
/// （不止回看窗口的最新 200 条）生成带 UTF-8 标记的表格文件，Excel 直接双击
/// 打开中文不乱码；表头与内容按当前语言出（第 2 波三语），保存框挂 CSV
/// 筛选器（修复此前错挂 JSON 筛选器的问题）。还没有任何留底时明确报错；
/// 用户取消返回 None。
#[tauri::command]
pub async fn export_history_csv(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<Option<String>, String> {
    crate::win::require_settings_window(&window)?;
    use agentbell_core::i18n::{t, t1, Key};
    let state = state.inner().clone();
    let lang = state.effective_language();
    let name = format!(
        "agentbell-history-{}.csv",
        chrono::Local::now().format("%Y%m%d")
    );
    let result = tauri::async_runtime::spawn_blocking(move || {
        let entries = state.history_all_entries();
        if entries.is_empty() {
            return Err(t(Key::CsvNoHistory, lang).to_string());
        }
        let content = crate::history::history_csv(&entries, lang);
        let Some(target) = filedlg::save_file(
            lang,
            t(Key::DlgTitleExportHistoryCsv, lang),
            &name,
            "csv",
            Key::FilterCsv,
        )?
        else {
            return Ok(None);
        };
        agentbell_core::util::atomic_write(&target, content.as_bytes())
            .map_err(|e| t1(Key::WriteFailed, lang, &e.to_string()))?;
        Ok(Some(target.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|e| t1(Key::ExportRunError, lang, &e.to_string()))?;
    if let Ok(Some(p)) = &result {
        crate::pipe::log(&format!("history exported csv path={p}"));
    }
    result
}

/// 设置页「导出历史记录 · JSON 原始文件」（第 8 波 history-export）：把全量
/// 留底逐行记录整理成一个 JSON 数组写盘（留底原始记录不翻译），方便搬去
/// 别的工具或留档比对。其余口径与 CSV 导出一致。
#[tauri::command]
pub async fn export_history_json(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<Option<String>, String> {
    crate::win::require_settings_window(&window)?;
    use agentbell_core::i18n::{t, t1, Key};
    let state = state.inner().clone();
    let lang = state.effective_language();
    let name = format!(
        "agentbell-history-{}.json",
        chrono::Local::now().format("%Y%m%d")
    );
    let result = tauri::async_runtime::spawn_blocking(move || {
        let entries = state.history_all_entries();
        if entries.is_empty() {
            return Err(t(Key::CsvNoHistory, lang).to_string());
        }
        let content = crate::history::history_json(&entries);
        let Some(target) = filedlg::save_file(
            lang,
            t(Key::DlgTitleExportHistoryJson, lang),
            &name,
            "json",
            Key::FilterJson,
        )?
        else {
            return Ok(None);
        };
        agentbell_core::util::atomic_write(&target, content.as_bytes())
            .map_err(|e| t1(Key::WriteFailed, lang, &e.to_string()))?;
        Ok(Some(target.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|e| t1(Key::ExportRunError, lang, &e.to_string()))?;
    if let Ok(Some(p)) = &result {
        crate::pipe::log(&format!("history exported json path={p}"));
    }
    result
}

/// 场景预设（纯逻辑）：一键切换提醒节奏，保留本机与个人偏好（语言、自启、位置、
/// 屏幕、主题、自定义音频、静音名单、快捷键、人声与防窥）。
pub fn apply_scenario_preset(
    base: &Settings,
    preset: &str,
    lang: agentbell_core::i18n::Lang,
) -> Result<Settings, String> {
    let mut next = base.clone();
    match preset.trim().to_ascii_lowercase().as_str() {
        "balanced" => {
            next.sound = true;
            next.voice = true;
            next.voice_scope = VoiceScope::All;
            next.voice_volume = 90;
            next.normal_style = NormalStyle::Card;
            next.alert_style = AlertStyle::Card;
            next.realert = true;
            next.realert_pace = RealertPace::Standard;
            next.notify_errors = false;
            next.auto_hide_secs = 8;
            next.needs_input_auto_hide = false;
            next.mask_enabled = false;
            next.fullscreen_mute = false;
        }
        "focus" => {
            next.sound = false;
            next.voice = false;
            next.normal_style = NormalStyle::Bar;
            next.alert_style = AlertStyle::Card;
            next.realert = false;
            next.notify_errors = false;
            next.auto_hide_secs = 5;
            next.mask_enabled = false;
            next.fullscreen_mute = true;
        }
        "loud" => {
            next.sound = true;
            next.voice = true;
            next.voice_scope = VoiceScope::All;
            next.voice_volume = 100;
            next.normal_style = NormalStyle::Card;
            next.alert_style = AlertStyle::Card;
            next.realert = true;
            next.realert_pace = RealertPace::Persistent;
            next.notify_errors = true;
            next.auto_hide_secs = 15;
            next.needs_input_auto_hide = false;
            next.mask_enabled = true;
            next.fullscreen_mute = false;
        }
        "presentation" => {
            next.sound = false;
            next.voice = false;
            next.normal_style = NormalStyle::Bar;
            next.alert_style = AlertStyle::Card;
            next.realert = false;
            next.notify_errors = false;
            next.auto_hide_secs = 5;
            next.mask_enabled = false;
            next.fullscreen_mute = true;
            next.privacy_hide_details = true;
        }
        other => {
            return Err(agentbell_core::i18n::t1(
                agentbell_core::i18n::Key::PresetUnknown,
                lang,
                other,
            ));
        }
    }
    Ok(next)
}

#[tauri::command]
pub fn apply_settings_preset(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    preset: String,
) -> Result<serde_json::Value, String> {
    crate::win::require_settings_window(&window)?;
    let lang = state.effective_language();
    let applied = {
        let _guard = crate::state::lock_or_recover(settings_mutation_lock());
        let previous = crate::state::lock_or_recover(&state.settings).clone();
        let next = apply_scenario_preset(&previous, &preset, lang)?;
        apply_settings(state.inner().as_ref(), &previous, next)?;
        crate::state::lock_or_recover(&state.settings).clone()
    };
    prune_unused_sounds(&applied);
    crate::pipe::log(&format!("settings preset applied preset={preset}"));
    Ok(settings_value_with_langs(&applied))
}

/// 导出最近 30 天提醒历史为 Markdown 摘要（按当前语言排版，原子写入）。
#[tauri::command]
pub async fn export_history_markdown(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<Option<String>, String> {
    crate::win::require_settings_window(&window)?;
    use agentbell_core::i18n::{t, t1, Key};
    let path = crate::state::lock_or_recover(&state.history_file).clone();
    let lang = state.effective_language();
    let name = format!(
        "agentbell-digest-{}.md",
        chrono::Local::now().format("%Y%m%d")
    );
    let result = tauri::async_runtime::spawn_blocking(move || {
        let records = agentbell_core::history_stats::read_history_records(&path);
        if records.is_empty() {
            return Err(t(Key::CsvNoHistory, lang).to_string());
        }
        let content = agentbell_core::history_stats::render_markdown_digest(
            &records,
            30,
            chrono::Local::now(),
            lang,
        );
        let Some(target) = filedlg::save_file(
            lang,
            t(Key::DlgTitleExportHistoryMd, lang),
            &name,
            "md",
            Key::FilterMarkdown,
        )?
        else {
            return Ok(None);
        };
        agentbell_core::util::atomic_write(&target, content.as_bytes())
            .map_err(|e| t1(Key::WriteFailed, lang, &e.to_string()))?;
        Ok(Some(target.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|e| t1(Key::ExportRunError, lang, &e.to_string()))?;
    if let Ok(Some(p)) = &result {
        crate::pipe::log(&format!("history exported markdown path={p}"));
    }
    result
}

/// 设置页选自定义提示音：弹系统文件框（标题、筛选器与报错按当前语言，
/// 第 2 波三语），选中的音频复制进数据目录，返回副本路径。用户取消返回
/// None；其余失败（格式不支持、文件太大、复制失败）带原因给界面显示。
#[tauri::command]
pub async fn pick_sound_file(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<Option<String>, String> {
    crate::win::require_settings_window(&window)?;
    use agentbell_core::i18n::{t1, Key};
    let lang = state.effective_language();
    let stored =
        tauri::async_runtime::spawn_blocking(move || -> Result<Option<PathBuf>, String> {
            let Some(src) = crate::sound::pick(lang)? else {
                return Ok(None);
            };
            Ok(Some(crate::sound::store(&src, lang)?))
        })
        .await
        .map_err(|e| t1(Key::PickBoxError, lang, &e.to_string()))??;
    let Some(stored) = stored else {
        return Ok(None);
    };
    crate::pipe::log(&format!("sound custom path={}", stored.display()));
    Ok(Some(stored.to_string_lossy().into_owned()))
}

/// 设置页「试听」：只放提示音（不念语音），且不看提示音开关——点了就是要听。
/// `path` 用于试听刚选好、还没保存的文件；不传就按当前设置放。
#[tauri::command]
pub fn preview_sound(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    path: Option<String>,
) -> Result<(), String> {
    crate::win::require_settings_window(&window)?;
    state.preview_sound(path);
    Ok(())
}

/// 设置页「试念一句」：按界面当前选的嗓音、语速与音量念一句示例（3.9）。
/// 参数由界面直接带上，不等保存落盘，点了立刻能听到效果。
#[tauri::command]
pub fn preview_voice(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    voice: Option<String>,
    rate: i32,
    volume: u8,
) -> Result<(), String> {
    crate::win::require_settings_window(&window)?;
    state.preview_voice(voice, rate, volume);
    Ok(())
}

/// 设置页「打开历史记录」：与托盘菜单的「历史提醒」走同一入口（4.6 第一步）。
#[tauri::command]
pub fn open_history_view(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<(), String> {
    crate::win::require_settings_window(&window)?;
    state.open_history();
    Ok(())
}

/// 设置页「快捷键」各行的注册状态（本批）：动作 → 是否已成功注册。
/// 开着开关且选了键位但这里返回 false，即键位被系统或其他程序占用，
/// 界面据此在该行标注「键位被占用，换个组合」。
#[tauri::command]
pub fn hotkey_status(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<serde_json::Value, String> {
    crate::win::require_settings_window(&window)?;
    Ok(state.hotkey_status())
}

/// 设置页「嗓音」下拉的数据：本机已装的五语可用人声（简中/繁中/英文/日文/西文，条目
/// 带语种标识，第 4 波）——界面据此在下拉里区分语种，不再只列中文人声。
/// 朗读接口在本机枚举，全程不联网；枚举失败返回空列表，界面据此隐藏该选项。
#[tauri::command]
pub async fn list_voices(
    window: tauri::WebviewWindow,
) -> Result<Vec<crate::audio::VoiceInfo>, String> {
    crate::win::require_settings_window(&window)?;
    Ok(
        tauri::async_runtime::spawn_blocking(crate::audio::list_supported_voices)
            .await
            .unwrap_or_default(),
    )
}

/// 设置页右下角「发送测试提醒」：按当前设置弹一张卡片，方便预览位置。
#[tauri::command]
pub fn send_test(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<(), String> {
    crate::win::require_settings_window(&window)?;
    state.emit_test();
    Ok(())
}

// ---------------- 设置窗口的界面状态（本次运行期间，不落盘） ----------------

/// 主界面一级视图与列表页签的名单常量及回落归一化（单一事实源在 win.rs）。
/// 正式代码一律直接走 `crate::win::…`；这里只给本模块的页面源码自动检查
/// 转出一份，所以仅在测试构建里存在，免得正式程序里留着没人用的转出。
#[cfg(test)]
pub use crate::win::{
    normalize_main_tab, normalize_main_view, MAIN_DEFAULT_TAB, MAIN_DEFAULT_VIEW, MAIN_TAB_IDS,
    MAIN_VIEW_IDS,
};

/// 设置页左栏的分类（按显示顺序）。页面记忆与校验都以这份清单为准：页面里
/// 各分类页的 `data-page` 取值必须与这里一一对应。
pub const SETTINGS_PAGE_IDS: [&str; 11] = [
    "general",
    "appearance",
    "indicators",
    "scope",
    "dnd",
    "sound",
    "voice",
    "agents",
    "handoff",
    "hotkeys",
    "data",
];

/// 校验分类名：清单里的原样返回，其余（旧值、手改、空串）一律回第一项「常规」。
pub fn normalize_settings_page(page: &str) -> &str {
    if SETTINGS_PAGE_IDS.contains(&page) {
        page
    } else {
        SETTINGS_PAGE_IDS[0]
    }
}

/// 主界面上次停留的落点：窗口打开时页面先问这个，再决定显示哪个一级视图、
/// 列表页签与分类页（三区工作台，产品决定 8）。无效值在返回前按回退档归一。
/// 另带当前生效语言（effective_language，第 2 波）：主界面每次新建打开与
/// 首屏加载都从这里同步语言，防止先闪简中再切语言。
pub fn get_settings_ui_inner(state: &AppState) -> serde_json::Value {
    let (view, tab, page) = {
        let memory = crate::state::lock_or_recover(&state.settings_win);
        (memory.view.clone(), memory.tab.clone(), memory.page.clone())
    };
    let language = state.effective_language().code().to_string();
    serde_json::json!({
        "view": crate::win::normalize_main_view(&view),
        "tab": crate::win::normalize_main_tab(&tab),
        "page": normalize_settings_page(&page),
        "effective_language": language,
    })
}

/// 主界面上次停留的落点：窗口打开时页面先问这个，再决定显示哪个一级视图、
/// 列表页签与分类页（三区工作台，产品决定 8）。
#[tauri::command]
pub fn get_settings_ui(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<serde_json::Value, String> {
    crate::win::require_settings_window(&window)?;
    Ok(get_settings_ui_inner(state.inner().as_ref()))
}

/// 主界面切换落点时记下的实质逻辑（只在本次运行期间，不落盘）：一级视图、
/// 列表页签与分类页三个字段都可以单独保存——没给（None）的字段不动，
/// 给了的按回退档归一（无效值回落到概览 / 待处理 / 常规）。
pub fn save_settings_ui_inner(
    state: &AppState,
    view: Option<String>,
    tab: Option<String>,
    page: Option<String>,
) {
    let view = view.map(|v| crate::win::normalize_main_view(&v).to_string());
    let tab = tab.map(|t| crate::win::normalize_main_tab(&t).to_string());
    let page = page.map(|p| normalize_settings_page(&p).to_string());
    let mut memory = crate::state::lock_or_recover(&state.settings_win);
    if let Some(view) = view {
        memory.view = view;
    }
    if let Some(tab) = tab {
        memory.tab = tab;
    }
    if let Some(page) = page {
        memory.page = page;
    }
}

/// 主界面切换落点时记下（只在本次运行期间，不落盘）。
#[tauri::command]
pub fn save_settings_ui(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    view: Option<String>,
    tab: Option<String>,
    page: Option<String>,
) -> Result<(), String> {
    crate::win::require_settings_window(&window)?;
    save_settings_ui_inner(state.inner().as_ref(), view, tab, page);
    Ok(())
}

/// 主界面左下角「运行状态」的数据：暂停、限时静音、会议模式、定时免打扰、
/// 夜间轻声与待处理条数，与托盘角标同一套判断口径。免打扰与夜间轻声是
/// 三区工作台新增的两项（生效与否 + 距窗口结束还剩多少秒）。
fn status_snapshot(state: &AppState) -> serde_json::Value {
    serde_json::json!({
        "paused": state.paused_active(),
        "muted": state.mute_remaining_secs().is_some(),
        "mute_remaining_secs": state.mute_remaining_secs(),
        "meeting": state.meeting_active(),
        "meeting_remaining_secs": state.meeting_remaining_secs(),
        "dnd": state.dnd_active(),
        "dnd_remaining_secs": state.dnd_remaining_secs(),
        "quiet": state.quiet_active(),
        "quiet_remaining_secs": state.quiet_remaining_secs(),
        "pending": state.pending(),
    })
}

/// 设置页「运行状态」：窗口可见时页面定期来问，数字与托盘保持一致。
#[tauri::command]
pub fn settings_status(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<serde_json::Value, String> {
    crate::win::require_settings_window(&window)?;
    Ok(status_snapshot(&state))
}

/// 设置页「暂停 / 恢复」按钮：与托盘菜单同一入口，返回切换后的运行状态。
#[tauri::command]
pub fn settings_toggle_pause(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<serde_json::Value, String> {
    crate::win::require_settings_window(&window)?;
    state.toggle_pause();
    Ok(status_snapshot(&state))
}

/// 设置页「静音 / 取消」按钮：与静音快捷键同一入口（按「快捷静音默认时长」静音，
/// 静音中则取消），返回切换后的运行状态。
#[tauri::command]
pub fn settings_toggle_mute(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<serde_json::Value, String> {
    crate::win::require_settings_window(&window)?;
    state.toggle_mute();
    Ok(status_snapshot(&state))
}

/// 设置页「待处理列表」按钮：与托盘菜单同一入口。
#[tauri::command]
pub fn settings_open_pending_list(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<(), String> {
    crate::win::require_settings_window(&window)?;
    state.open_pending_list();
    Ok(())
}

/// 设置页「打开数据文件夹」（本次任务 3）：在文件管理器中打开程序数据目录
/// （留底、设置、备份都在那里），方便自查与清理。打开失败只记运行流水账，
/// 不打断界面。
#[tauri::command]
pub fn open_data_folder(window: tauri::WebviewWindow) -> Result<(), String> {
    crate::win::require_settings_window(&window)?;
    let dir = agentbell_core::paths::data_dir();
    let opened = crate::win::open_external_public(dir.to_string_lossy().as_ref());
    crate::pipe::log(&format!(
        "open data folder path={} ok={opened}",
        dir.display()
    ));
    Ok(())
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;

    // ---------------- 设置页完整性：脚本点名的元素必须在页面里，且只出现一次 ----------------
    // 设置页是单文件手写页面，控件全靠固定编号接脚本；重排页面时最容易犯的错是
    // 搬漏一个编号或写重。这几项检查直接读页面源码核对，不依赖浏览器。

    const SETTINGS_HTML: &str = include_str!("../ui/settings.html");

    /// 页面分两段：`<script>` 之前是标记（样式与界面结构），之后是脚本。
    fn settings_markup_and_script() -> (&'static str, &'static str) {
        let (markup, rest) = SETTINGS_HTML
            .split_once("<script>")
            .expect("设置页要有脚本");
        let script = rest
            .split_once("</script>")
            .map(|(body, _)| body)
            .unwrap_or(rest);
        (markup, script)
    }

    /// 找出文本里所有紧跟在 prefix 后面的双引号串（如 `getElementById("x")` 里的 x）。
    fn quoted_after<'a>(text: &'a str, prefix: &str) -> Vec<&'a str> {
        let mut found = Vec::new();
        let mut rest = text;
        while let Some(at) = rest.find(prefix) {
            let after = &rest[at + prefix.len()..];
            if let Some(end) = after.find('"') {
                found.push(&after[..end]);
            }
            rest = after;
        }
        found
    }

    #[test]
    fn settings_page_markup_ids_are_unique() {
        let (markup, _) = settings_markup_and_script();
        let mut ids = quoted_after(markup, "id=\"");
        ids.sort_unstable();
        let duplicate = ids.windows(2).find(|pair| pair[0] == pair[1]);
        assert!(
            duplicate.is_none(),
            "设置页里有重复的元素编号：{:?}",
            duplicate.map(|pair| pair[0])
        );
    }

    #[test]
    fn settings_page_script_finds_every_element_it_names() {
        let (markup, script) = settings_markup_and_script();
        // 动态拼出来的编号（"tier-" + key 这类）以连字符结尾，不在这里核对。
        for id in quoted_after(script, "getElementById(\"") {
            if id.ends_with('-') {
                continue;
            }
            let marker = format!("id=\"{id}\"");
            let count = markup.matches(&marker).count();
            assert_eq!(
                count, 1,
                "脚本引用的 #{id} 应在页面里恰好出现一次，实际 {count} 次"
            );
        }
    }

    #[test]
    fn settings_page_every_bound_seg_has_options() {
        let (markup, script) = settings_markup_and_script();
        let bound = quoted_after(script, "bindSeg(document.getElementById(\"");
        assert!(bound.len() >= 20, "分段控件绑定数量异常：{}", bound.len());
        for seg in bound {
            let marker = format!("id=\"{seg}\"");
            let start = markup
                .find(&marker)
                .unwrap_or_else(|| panic!("绑定的分段控件 #{seg} 不在页面里"));
            let end = markup[start..]
                .find("</div>")
                .unwrap_or(markup.len() - start)
                + start;
            let block = &markup[start..end];
            assert!(block.contains("data-v="), "分段控件 #{seg} 没有任何选项");
        }
    }

    #[test]
    fn settings_page_pages_match_backend_list() {
        let (markup, _) = settings_markup_and_script();
        let mut pages = quoted_after(markup, "data-page=\"");
        pages.sort_unstable();
        pages.dedup();
        let mut expected: Vec<&str> = SETTINGS_PAGE_IDS.to_vec();
        expected.sort_unstable();
        assert_eq!(
            pages, expected,
            "页面里的分类页与后台 SETTINGS_PAGE_IDS 不一致"
        );
    }

    #[test]
    fn settings_page_name_falls_back_to_general() {
        assert_eq!(normalize_settings_page("sound"), "sound");
        assert_eq!(normalize_settings_page("data"), "data");
        assert_eq!(normalize_settings_page("general"), "general");
        assert_eq!(normalize_settings_page(""), SETTINGS_PAGE_IDS[0]);
        assert_eq!(
            normalize_settings_page("no-such-page"),
            SETTINGS_PAGE_IDS[0]
        );
    }

    #[test]
    fn settings_page_views_match_backend_list() {
        let (markup, _) = settings_markup_and_script();
        let mut views = quoted_after(markup, "data-view=\"");
        views.sort_unstable();
        views.dedup();
        let mut expected: Vec<&str> = MAIN_VIEW_IDS.to_vec();
        expected.sort_unstable();
        assert_eq!(
            views, expected,
            "页面里的一级视图与后台 MAIN_VIEW_IDS 不一致"
        );

        // 每个一级视图都要同时有一级导航按钮（.rail-btn）和视图容器（.view）。
        for view in MAIN_VIEW_IDS {
            let nav_btn = format!("class=\"rail-btn\" data-view=\"{view}\"");
            let container_marker = format!("data-view=\"{view}\"");
            assert_eq!(
                markup.matches(&nav_btn).count(),
                1,
                "一级导航条应恰好包含一个 {view} 按钮"
            );
            assert!(
                markup.matches(&container_marker).count() >= 2,
                "视图 {view} 应同时具备导航按钮和视图容器"
            );
        }
    }

    #[test]
    fn settings_page_list_tabs_match_backend_list() {
        let (markup, _) = settings_markup_and_script();
        let mut tabs = quoted_after(markup, "data-tab=\"");
        tabs.sort_unstable();
        tabs.dedup();
        let mut panels = quoted_after(markup, "data-tab-panel=\"");
        panels.sort_unstable();
        panels.dedup();
        let mut expected: Vec<&str> = MAIN_TAB_IDS.to_vec();
        expected.sort_unstable();
        assert_eq!(tabs, expected, "列表页签按钮与后台 MAIN_TAB_IDS 不一致");
        assert_eq!(panels, expected, "列表页签面板与后台 MAIN_TAB_IDS 不一致");
    }

    #[test]
    fn settings_page_exposes_main_hooks_and_clean_brand() {
        let (markup, script) = settings_markup_and_script();
        assert_eq!(
            SETTINGS_HTML.matches("<script>").count(),
            1,
            "页面只能有一处 <script>，避免破坏页面源码切分检查"
        );
        assert!(
            markup.contains("<title>AgentBell</title>"),
            "窗口标题应只显示 AgentBell，不带「设置」"
        );
        assert!(
            !markup.contains("AgentBell 设置") && !markup.contains("brand-sub"),
            "左上角品牌应只显示 AgentBell，不带「设置」"
        );
        assert!(
            script.contains("window.agentbellMainRefresh ="),
            "页面脚本应暴露后台刷新钩子 window.agentbellMainRefresh"
        );
        assert!(
            script.contains("window.agentbellTheme ="),
            "页面脚本应暴露主题响应钩子 window.agentbellTheme"
        );
        assert!(
            script.contains("function showView("),
            "页面脚本应提供一级视图切换函数 showView"
        );
    }

    #[test]
    fn settings_page_main_view_and_tab_fallback() {
        for view in MAIN_VIEW_IDS {
            assert_eq!(normalize_main_view(view), view);
        }
        for bad in ["", " ", "home", "Overview", "SETTINGS", "unknown"] {
            assert_eq!(normalize_main_view(bad), MAIN_DEFAULT_VIEW);
        }
        for tab in MAIN_TAB_IDS {
            assert_eq!(normalize_main_tab(tab), tab);
        }
        for bad in ["", " ", "done", "Pending", "HISTORY", "unknown"] {
            assert_eq!(normalize_main_tab(bad), MAIN_DEFAULT_TAB);
        }
    }

    #[test]
    fn settings_page_overview_popovers_match_product_tiers() {
        let (markup, _) = settings_markup_and_script();
        assert_eq!(
            quoted_after(markup, "data-mute-mins=\""),
            vec!["30", "60", "180", "0"],
            "静音浮层档位应为 30 分钟 / 1 小时 / 3 小时 / 取消静音"
        );
        assert_eq!(
            quoted_after(markup, "data-meeting-mins=\""),
            vec!["30", "60", "120", "0"],
            "会议模式浮层档位应为 30 分钟 / 1 小时 / 2 小时 / 关闭（产品决定 9）"
        );
    }

    #[test]
    fn settings_page_overview_uses_main_commands_and_shared_helpers() {
        let (_, script) = settings_markup_and_script();
        for expected in [
            "window.agentbellViewHooks.onOverview =",
            "window.agentbellListFocus",
            "invoke(\"main_pending\")",
            "invoke(\"main_quota\")",
            "invoke(\"main_agents_projects\")",
            "invoke(\"main_ack\"",
            "invoke(\"main_open_session\"",
            "invoke(\"main_show_last\")",
            "invoke(\"main_mute\"",
            "invoke(\"main_set_meeting\"",
            "function renderReminderRowHtml(",
            "function bindReminderListActions(",
            "function maskReminderForDisplay(",
            "function formatQuotaCountdown(",
            "function tickLiveTimes(",
            "visibilitychange",
        ] {
            assert!(
                script.contains(expected),
                "概览视图脚本缺少必要接口或共用函数：{expected}"
            );
        }
        // 主界面绝不能去调角落小卡片专用命令（产品决定 3 / 拆联动）。
        for forbidden in [
            "invoke(\"ack\"",
            "invoke(\"ack_one\"",
            "invoke(\"open_session\"",
            "invoke(\"dismiss\"",
        ] {
            assert!(
                !script.contains(forbidden),
                "主界面不应调用角落卡片命令：{forbidden}"
            );
        }
        assert_eq!(
            script.matches("setInterval(").count(),
            1,
            "页面应只保留唯一一个统一对表定时器，禁止各卡片各自轮询"
        );
        assert!(
            script.contains("setInterval(tickLiveTimes, 30000)"),
            "倒计时统一对表周期应为 30 秒"
        );
    }

    #[test]
    fn settings_page_overview_sections_and_honest_quota_copy() {
        let (markup, script) = settings_markup_and_script();
        for id in [
            "ovControl",
            "ovPendingList",
            "ovQuotaBody",
            "ovAgentsProjectsBody",
            "mainNotice",
        ] {
            let marker = format!("id=\"{id}\"");
            assert_eq!(
                markup.matches(&marker).count(),
                1,
                "概览必备区块 #{id} 应恰好出现一次"
            );
        }
        assert!(
            markup.contains("目前只支持 Codex") && script.contains("目前只支持 Codex"),
            "Codex 额度卡应如实写明目前只支持 Codex"
        );
        assert!(
            script.contains("额度窗口重置后等新数据"),
            "Codex 额度卡在窗口过期或无新数据时应如实写明等待新数据"
        );
    }

    // ---------------- 列表视图（第 4 波）：区块与接口的源码检查 ----------------

    /// 列表视图的必备区块：三个页签的固定容器、防窥临时显示按钮、待处理的
    /// 「全部确认」、历史的筛选控件与「加载更多」、分组卡容器，以及底栏计数位。
    /// 每个都必须恰好出现一次——脚本按固定编号接这些元素，写重或搬漏都会静默失灵。
    #[test]
    fn settings_page_list_view_has_required_sections() {
        let (markup, _) = settings_markup_and_script();
        for id in [
            "listTabs",
            "listHeaderActions",
            "listPrivacyBtn",
            "listTabPending",
            "listTabHistory",
            "listTabAgents",
            "listPendingNote",
            "listAckAllBtn",
            "listPendingList",
            "listHistoryFilters",
            "histAgentSel",
            "histProjectSel",
            "histLevelSel",
            "histKeyword",
            "histExportCsvBtn",
            "histExportJsonBtn",
            "histClearBtn",
            "listHistoryList",
            "listHistoryMore",
            "histMoreBtn",
            "listAgentsSettingsBtn",
            "listAgentsBody",
            "listFooterText",
            "listFooterActions",
        ] {
            let marker = format!("id=\"{id}\"");
            assert_eq!(
                markup.matches(&marker).count(),
                1,
                "列表必备区块 #{id} 应恰好出现一次"
            );
        }
        // 防窥按钮初始隐藏、待处理「全部确认」初始不可点：没读到数据前不给误动作。
        assert!(
            markup.contains("id=\"listPrivacyBtn\" hidden"),
            "防窥临时显示按钮应初始隐藏，读到防窥档后再显示"
        );
        assert!(
            markup.contains("id=\"listAckAllBtn\" disabled"),
            "「全部确认」应初始置灰，读到待处理清单后再启用"
        );
    }

    /// 列表视图脚本应走主界面专用命令与容器级事件委托：历史筛选与分页走
    /// main_history，汇总走 main_agents_projects，全部确认走 main_ack_all，
    /// 导出与清空复用既有命令；三个页签的动态行统一由外层固定容器接管点击
    /// （bindReminderListActions），不给动态行编固定编号。
    #[test]
    fn settings_page_list_view_uses_main_commands_and_delegation() {
        let (_, script) = settings_markup_and_script();
        for expected in [
            "window.agentbellViewHooks.onList =",
            "invoke(\"main_pending\")",
            "invoke(\"main_history\"",
            "invoke(\"main_agents_projects\")",
            "invoke(\"main_ack_all\")",
            "invoke(\"main_open_history_entry\"",
            "invoke(\"export_history_csv\")",
            "invoke(\"export_history_json\")",
            "invoke(\"clear_history\")",
            "bindReminderListActions(document.getElementById(\"listPendingList\")",
            "bindReminderListActions(document.getElementById(\"listHistoryList\")",
            "bindReminderListActions(document.getElementById(\"listAgentsBody\")",
            "function paintListFooter(",
            "function refreshListForReason(",
            "function consumeListFocus(",
            "listTabDots",
        ] {
            assert!(
                script.contains(expected),
                "列表视图脚本缺少必要接口或共用函数：{expected}"
            );
        }
        // 关键词防抖应为 300 毫秒（任务书口径）。
        assert!(
            script.contains("setTimeout(() => refreshHistoryList(true), 300)"),
            "历史关键词筛选应防抖 300 毫秒"
        );
    }

    // ---------------- 设置说明精简（第 1 波）：避坑提示与搜索清单的源码检查 ----------------

    /// 设置说明按「适中精简」瘦身定稿：所有关键避坑提示必须一字不少地留在页面上；
    /// 4 处开发期对照词「（现状）」与过时的「最新 200 条」应已清理；3 处完全
    /// 自解释项说明留空但元素保留，保持页面结构完整。
    #[test]
    fn settings_page_hints_slimmed_keep_key_caveats() {
        let (markup, _) = settings_markup_and_script();
        for must_keep in [
            // 托盘左键智能切换与防窥两行都要带「显示最后一条」（搜索词）。
            "否则显示最后一条",
            "历史留底与托盘「显示最后一条」仍看全",
            // 界面主题不影响边缘光晕；界面主题已联动本设置窗口。
            "切换弹窗、横条、胶囊与本窗口的深色/浅色外观；边缘光晕不受影响",
            // 清卡或收起不算已确认。
            "按上方时长收起，收起后仍留在待处理",
            "发新指令后自动收起该对话卡片（不算已确认）",
            "「确认掉」仅清卡、不算确认",
            // 配额告警：仅支持 Codex 且读本机记录不联网。
            "仅支持 Codex，读本机记录不联网，跌破阈值各报一次",
            // 免打扰子开关同时管免打扰和安静时段（第 1 波新补的短说明）。
            "待确认与出错在免打扰和安静时段照常出声",
            // 全屏探测可能不准。
            "（无边框可能不准）",
            // 同类冷却关闭仍合并 5 秒连发。
            "关闭仍合并 5 秒内连发",
            // 重呼三档具体秒数与轮数。
            "温和 60秒/3分·2轮；标准 30秒/2分·3轮；执着 30秒/90秒·5轮",
            // 生效前提：音量 / 音色 / 停顿 / 静音时长。
            "仅自定义提示音可调，系统默认音无法调节",
            "仅系统默认音生效，不影响自定义提示音",
            "提示音后停顿再播报；提示音关闭时不生效",
            "仅控制快捷键静音时长，再按一次即可取消",
            // 关闭历史不删旧留底。
            "关闭后停止新增，已有记录保留",
            // 数据文件夹内容与导出格式（CSV / JSON 搜索词）。
            "导出全部历史（CSV 表格 / JSON 原始格式）；数据文件夹含历史、设置与接入备份",
            // 导入配置不改本机开机自启。
            "导入不改开机自启，缺失音频或人声退回默认",
            // 系统通知留通知中心（Windows / 系统通知搜索词）。
            "系统通知会留在 Windows 通知中心",
        ] {
            assert!(
                markup.contains(must_keep),
                "精简后的设置说明必须保留关键避坑句：{must_keep}"
            );
        }

        // 开发期对照词「（现状）」与过时的「最新 200 条」应全部清理。
        for must_drop in ["（现状）", "最新 200 条"] {
            assert!(
                !markup.contains(must_drop),
                "设置页不应再出现开发期或过时字样：{must_drop}"
            );
        }

        // 3 处完全自解释项（开机自动启动 / 出现屏幕 / 胶囊位置）说明留空但元素保留。
        assert_eq!(
            markup.matches("<span class=\"hint\"></span>").count(),
            3,
            "完全自解释的 3 处说明应留空且恰好 3 处"
        );
    }

    #[test]
    fn settings_page_every_icon_use_matches_svg_symbol() {
        let (markup, _) = settings_markup_and_script();
        let defs = quoted_after(markup, "<symbol id=\"");
        let uses = quoted_after(markup, "href=\"#");
        let missing: Vec<&str> = uses
            .iter()
            .filter(|id| id.starts_with("i-"))
            .filter(|id| !defs.contains(id))
            .copied()
            .collect();
        assert!(
            missing.is_empty(),
            "settings.html 中引用了不存在的 SVG 图标：{missing:?}"
        );
    }

    #[test]
    fn all_ui_html_pages_have_no_undefined_css_vars() {
        let pages: &[(&str, &str)] = &[
            ("settings.html", include_str!("../ui/settings.html")),
            ("index.html", include_str!("../ui/index.html")),
            ("mask.html", include_str!("../ui/mask.html")),
            ("capsule.html", include_str!("../ui/capsule.html")),
            ("glow.html", include_str!("../ui/glow.html")),
        ];
        for (name, html) in pages {
            let mut css = String::new();
            let mut rest = *html;
            while let Some(s) = rest.find("<style") {
                let after = &rest[s..];
                let Some(gt) = after.find('>') else { break };
                let body_start = &after[gt + 1..];
                let Some(end) = body_start.find("</style>") else {
                    break;
                };
                css.push_str(&body_start[..end]);
                css.push('\n');
                rest = &body_start[end + "</style>".len()..];
            }
            let mut defs = std::collections::BTreeSet::new();
            let bytes = css.as_bytes();
            let mut i = 0;
            while i + 2 < bytes.len() {
                if bytes[i] == b'-' && bytes[i + 1] == b'-' {
                    let mut j = i + 2;
                    while j < bytes.len()
                        && (bytes[j].is_ascii_alphanumeric()
                            || bytes[j] == b'-'
                            || bytes[j] == b'_')
                    {
                        j += 1;
                    }
                    if j > i + 2 {
                        let var_name = &css[i..j];
                        let mut k = j;
                        while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                            k += 1;
                        }
                        if k < bytes.len() && bytes[k] == b':' {
                            defs.insert(var_name.to_string());
                        }
                    }
                    i = j;
                } else {
                    i += 1;
                }
            }
            let mut missing = std::collections::BTreeSet::new();
            let mut scan = css.as_str();
            while let Some(pos) = scan.find("var(--") {
                let after = &scan[pos + 4..];
                let end = after
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                    .unwrap_or(after.len());
                let var_name = &after[..end];
                let set_in_script = html.contains(&format!("setProperty(\"{var_name}\""));
                let has_fallback = after[end..].trim_start().starts_with(',');
                if !var_name.is_empty()
                    && !defs.contains(var_name)
                    && !(set_in_script && has_fallback)
                {
                    missing.insert(var_name.to_string());
                }
                scan = &after[end..];
            }
            assert!(
                missing.is_empty(),
                "{name} 存在未定义的 CSS 变量：{missing:?}"
            );
        }
    }

    /// 搜索清单建立逻辑：跳过键位占用红字（.hk-bad）与隐藏状态的说明，避免
    /// 「暂停 / 恢复」「静音切换」两行被键位报错字样顶掉真正的说明；同时收录
    /// 右侧控件文字，并支持 data-search 补充关键词（VS Code 等软件名）。
    #[test]
    fn settings_page_search_index_skips_hk_bad_and_reads_controls() {
        let (markup, script) = settings_markup_and_script();

        // 收集说明时按 .hk-bad 类名跳过键位占用红字，隐藏状态的说明同样不收。
        assert!(
            script.contains("classList.contains(\"hk-bad\")"),
            "搜索清单建立时应按 .hk-bad 类名跳过键位占用红字提示"
        );
        assert!(
            script.contains("hint.hidden || hint.closest(\"[hidden]\")"),
            "搜索清单建立时应跳过隐藏状态的说明元素"
        );

        // 搜索文本要带上右侧控件文字与 data-search 补充关键词。
        assert!(
            script.contains("el.querySelector(\".item-control\")"),
            "搜索清单应收录右侧分段按钮 / 下拉选项等控件文字"
        );
        assert!(
            script.contains("el.dataset.search"),
            "搜索清单应读取设置行的 data-search 补充关键词"
        );

        // 「仅匹配终端和编辑器窗口」行要带 VS Code / Cursor / JetBrains / Warp 关键词。
        assert!(
            markup.contains("data-search=\"vs code cursor jetbrains warp windows terminal\""),
            "仅匹配终端行应通过 data-search 补充 VS Code 等软件名关键词"
        );

        // 键位占用红字提示仍在页面上（三行快捷键各一条），只是不再进搜索清单。
        for id in ["hkBadOpenList", "hkBadPause", "hkBadMute"] {
            let marker = format!("class=\"hint hk-bad\" id=\"{id}\" hidden");
            assert_eq!(
                markup.matches(&marker).count(),
                1,
                "键位占用红字提示 #{id} 应恰好出现一次且初始隐藏"
            );
        }
    }

    // ---------------- 界面多语（第 3 波起，现为五语）：词典与翻译标记的源码检查 ----------------

    /// 多语词典的键清单与单个键的值共用这个取块函数：返回块头 `zh_cn: {`
    /// 之后、块尾独立一行 `    },` 之前的正文。书写约定：键值全部为
    /// `"键": "值"` 形态且值里不含半角引号——页面按这个格式写，这里按同一
    /// 约定解析，两处任一侧偏离都会被检查当场抓住。
    fn i18n_pack_body<'a>(script: &'a str, lang: &str) -> &'a str {
        let head = format!("{lang}: {{");
        let start = script
            .find(&head)
            .unwrap_or_else(|| panic!("多语词典缺少 {lang} 语言包"));
        let body = &script[start + head.len()..];
        let end = body
            .find("\n    },")
            .unwrap_or_else(|| panic!("{lang} 语言包的块尾不符合书写约定"));
        &body[..end]
    }

    /// 从页面脚本里提取多语词典某个语言包的键清单（第 3 波多语言界面）。
    fn i18n_pack_keys(script: &str, lang: &str) -> Vec<String> {
        let body = i18n_pack_body(script, lang);
        let mut keys = Vec::new();
        let mut cursor = 0;
        while let Some(step) = body[cursor..].find('"') {
            let at = cursor + step;
            let Some(rel) = body[at..].find("\": \"") else {
                break;
            };
            keys.push(body[at + 1..at + rel].to_string());
            let after_value_head = at + rel + "\": \"".len();
            let Some(value_len) = body[after_value_head..].find('"') else {
                break;
            };
            cursor = after_value_head + value_len + 1;
        }
        keys
    }

    /// 多语词典键集合（zh_cn / zh_tw / en / ja / es）完全一致无漏键：五个语言包
    /// 键数一致、无重复键，且互差为空——某种语言少一个键，界面上就会有一句
    /// 漏翻的文字回落简中，这项检查把它挡在编译测试阶段。
    #[test]
    fn settings_page_i18n_dict_keys_match_across_all_languages() {
        let (markup, script) = settings_markup_and_script();
        assert!(
            script.contains("const I18N") && !markup.contains("const I18N"),
            "多语词典必须放在页面唯一的脚本块内，不得另开脚本标签"
        );
        let zh = i18n_pack_keys(script, "zh_cn");
        assert!(zh.len() >= 100, "简中词包键数量异常：{}", zh.len());
        let mut zh_sorted = zh.clone();
        zh_sorted.sort();
        zh_sorted.dedup();
        assert_eq!(zh_sorted.len(), zh.len(), "简中词包存在重复键");
        for name in ["zh_tw", "en", "ja", "es"] {
            let pack = i18n_pack_keys(script, name);
            let mut pack_sorted = pack.clone();
            pack_sorted.sort();
            pack_sorted.dedup();
            assert_eq!(pack_sorted.len(), pack.len(), "{name} 词包存在重复键");
            let missing: Vec<&String> = zh.iter().filter(|k| !pack.contains(*k)).collect();
            let extra: Vec<&String> = pack.iter().filter(|k| !zh.contains(*k)).collect();
            assert!(
                missing.is_empty() && extra.is_empty(),
                "{name} 词包与简中键集合不一致：缺失 {missing:?}，多出 {extra:?}"
            );
        }
    }

    /// 取某个语言包里一个键的值（书写约定同上）。
    fn i18n_pack_value<'a>(script: &'a str, lang: &str, key: &str) -> &'a str {
        let body = i18n_pack_body(script, lang);
        let marker = format!("\"{key}\": \"");
        let at = body
            .find(&marker)
            .unwrap_or_else(|| panic!("{lang} 语言包缺少键 {key}"));
        let rest = &body[at + marker.len()..];
        let end = rest
            .find('"')
            .unwrap_or_else(|| panic!("{lang} 语言包的 {key} 值没有收尾引号"));
        &rest[..end]
    }

    /// 底栏常驻提示（`save_hint_default`）在窗口缩到最小（800×560）时也不能被
    /// 省略号截掉句尾。别的底栏提示一闪而过、截断了还有悬停全文可看，这一句
    /// 却是一直挂着的。2026-12-03 实测最小窗口下底栏留给它的宽度约为
    /// en 212px / ja 261px / es 154px（中文的按钮短，更宽裕），按各语言每字
    /// 实宽折算并留约一成余量，上限取：中文 16 字、日文 18 字、英文 34 个
    /// 字符、西文 21 个字符。改这句译文时别再写长。
    #[test]
    fn settings_page_footer_default_hint_fits_smallest_window() {
        let (_, script) = settings_markup_and_script();
        for (lang, max_chars) in [
            ("zh_cn", 16),
            ("zh_tw", 16),
            ("en", 34),
            ("ja", 18),
            ("es", 21),
        ] {
            let value = i18n_pack_value(script, lang, "save_hint_default");
            let len = value.chars().count();
            assert!(
                len <= max_chars,
                "{lang} 底栏常驻提示 {len} 个字符，超过最小窗口下能完整显示的上限 {max_chars}：{value}"
            );
        }
    }

    /// 每个绑定翻译标记（data-i18n 及其 -html / -title / -aria / -ph 变体）的
    /// 元素都要能在词典里找到对应键，语言行放在「常规」页、是含 6 个选项的下拉框，
    /// 切语言立即生效并重建搜索清单（任务 D 的页面侧约定）。
    #[test]
    fn settings_page_every_i18n_marker_has_dict_key() {
        let (markup, script) = settings_markup_and_script();
        let zh = i18n_pack_keys(script, "zh_cn");
        let mut markers = Vec::new();
        for prefix in [
            "data-i18n=\"",
            "data-i18n-html=\"",
            "data-i18n-title=\"",
            "data-i18n-aria=\"",
            "data-i18n-ph=\"",
        ] {
            markers.extend(quoted_after(markup, prefix));
        }
        assert!(
            markers.len() >= 100,
            "界面语言标记数量异常：{}",
            markers.len()
        );
        let missing: Vec<&str> = markers
            .iter()
            .filter(|k| !zh.iter().any(|z| z.as_str() == **k))
            .copied()
            .collect();
        assert!(
            missing.is_empty(),
            "这些翻译标记在词典里没有对应键：{missing:?}"
        );
        // 语言行在常规页（不新增设置分类）：uiLangSel 下拉框恰为 6 个选项
        // （跟随系统 / 简中 / 繁中 / 英文 / 日语 / 西班牙语）。
        let sel_start = markup
            .find("id=\"uiLangSel\"")
            .expect("界面语言下拉框 uiLangSel 应在页面里");
        let sel_end = markup[sel_start..]
            .find("</select>")
            .expect("uiLangSel 应有闭合标签")
            + sel_start;
        let sel_block = &markup[sel_start..sel_end];
        assert_eq!(
            quoted_after(sel_block, "value=\""),
            vec!["auto", "zh_cn", "zh_tw", "en", "ja", "es"],
            "界面语言行应为 6 个选项：跟随系统 / 简中 / 繁中 / 英文 / 日语 / 西班牙语"
        );
        // 五个语言选项的名字保持各自母语写法（不进词典），切错语言也认得出来；
        // 「跟随系统」一项随界面语言翻译。
        for native in [
            ">简体中文<",
            ">繁體中文<",
            ">English<",
            ">日本語<",
            ">Español<",
        ] {
            assert!(
                sel_block.contains(native),
                "语言选项应保持母语写法：{native}"
            );
        }
        assert!(
            sel_block.contains("data-i18n=\"lang_auto\""),
            "「跟随系统」选项应带翻译标记"
        );
        // 语言清单与下拉选项一致：词典包名恰为五种语言。
        for expected in ["zh_cn: {", "zh_tw: {", "en: {", "ja: {", "es: {"] {
            assert!(script.contains(expected), "词典缺少语言包：{expected}");
        }
        // 切换入口与立即生效（页面本地先切，不等保存往返）与搜索清单重建。
        for expected in [
            "window.agentbellLang =",
            "applyLanguageNow(",
            "buildSearchIndex();",
            "runSearch();",
        ] {
            assert!(
                script.contains(expected),
                "页面脚本缺少语言切换约定接口：{expected}"
            );
        }
    }

    // ---------------- 主界面落点记忆（三区工作台） ----------------

    /// 主界面落点记忆：无效的视图/页签/分类页保存时各自回落到默认
    /// （概览 / 待处理 / 常规），只存名单内的值；没给的字段不动。
    #[test]
    fn main_ui_memory_saves_normalized_and_keeps_unset() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let state = AppState::new(tx);
        *state.settings.lock().unwrap() = Settings::default();

        save_settings_ui_inner(
            &state,
            Some("list".into()),
            Some("history".into()),
            Some("sound".into()),
        );
        let memory = state.settings_win.lock().unwrap();
        assert_eq!(memory.view, "list");
        assert_eq!(memory.tab, "history");
        assert_eq!(memory.page, "sound");
        drop(memory);

        // 名单外的值各自回落：视图回「概览」、页签回「待处理」、分类回「常规」。
        save_settings_ui_inner(
            &state,
            Some("home".into()),
            Some("done".into()),
            Some("no-such-page".into()),
        );
        let memory = state.settings_win.lock().unwrap();
        assert_eq!(memory.view, "overview");
        assert_eq!(memory.tab, "pending");
        assert_eq!(memory.page, SETTINGS_PAGE_IDS[0]);
        drop(memory);

        // 没给的字段不动：只改页签，视图与分类页维持原样。
        save_settings_ui_inner(&state, None, Some("agents".into()), None);
        let memory = state.settings_win.lock().unwrap();
        assert_eq!(memory.view, "overview");
        assert_eq!(memory.tab, "agents");
        assert_eq!(memory.page, SETTINGS_PAGE_IDS[0]);
    }

    /// get_settings_ui 返回 view、tab、page 三个归一化后的落点：默认是
    /// 「概览 · 待处理 · 常规」，重启后回默认首页（产品决定 8）。
    #[test]
    fn get_settings_ui_returns_view_tab_page() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let state = AppState::new(tx);
        *state.settings.lock().unwrap() = Settings::default();
        let out = get_settings_ui_inner(&state);
        assert_eq!(out["view"], "overview");
        assert_eq!(out["tab"], "pending");
        assert_eq!(out["page"], SETTINGS_PAGE_IDS[0]);
        save_settings_ui_inner(&state, Some("list".into()), Some("agents".into()), None);
        let out = get_settings_ui_inner(&state);
        assert_eq!(out["view"], "list");
        assert_eq!(out["tab"], "agents");
    }

    // ---------------- 运行状态快照（免打扰 / 夜间轻声） ----------------

    /// 运行状态快照带上免打扰与夜间轻声两项：开关关着时报不生效、剩余为空；
    /// 开着且窗口盖住现在时报生效中并带剩余秒数。窗口用「一定包含现在」的
    /// 构造，不绑死任何一台机器的时钟。
    #[test]
    fn status_snapshot_includes_dnd_and_quiet() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let state = AppState::new(tx);
        *state.settings.lock().unwrap() = Settings::default();

        let snapshot = status_snapshot(&state);
        assert_eq!(snapshot["dnd"], false);
        assert_eq!(snapshot["dnd_remaining_secs"], serde_json::Value::Null);
        assert_eq!(snapshot["quiet"], false);
        assert_eq!(snapshot["quiet_remaining_secs"], serde_json::Value::Null);

        use chrono::Timelike;
        let m = chrono::Local::now().time();
        let now_min = m.hour() * 60 + m.minute();
        let (start, end) = ((now_min + 1439) % 1440, (now_min + 2) % 1440);
        {
            let mut s = state.settings.lock().unwrap();
            s.dnd_enabled = true;
            s.dnd_start_min = start;
            s.dnd_end_min = end;
            s.quiet_enabled = true;
            s.quiet_start_min = start;
            s.quiet_end_min = end;
        }
        let snapshot = status_snapshot(&state);
        assert_eq!(snapshot["dnd"], true);
        let secs = snapshot["dnd_remaining_secs"]
            .as_u64()
            .expect("应有剩余秒数");
        assert!(secs > 0 && secs <= 120, "剩余应在窗口长度内，实际 {secs}");
        assert_eq!(snapshot["quiet"], true);
        let secs = snapshot["quiet_remaining_secs"]
            .as_u64()
            .expect("应有剩余秒数");
        assert!(secs > 0 && secs <= 120, "剩余应在窗口长度内，实际 {secs}");
    }

    #[test]
    fn position_roundtrip() {
        for name in [
            "top_left",
            "top_center",
            "top_right",
            "center_left",
            "center",
            "center_right",
            "bottom_left",
            "bottom_center",
            "bottom_right",
        ] {
            let parsed: Position = name.parse().map_err(|_| ()).expect(name);
            assert_eq!(
                serde_json::to_string(&parsed).unwrap(),
                format!("\"{name}\"")
            );
        }
        assert!("nope".parse::<Position>().is_err());
    }

    #[test]
    fn place_bottom_right_matches_old_anchor() {
        // 与旧实现（写死的右下角 + 16 边距）完全一致。
        let (x, y) = Position::BottomRight.place(0, 0, 1920, 1040, 380, 178, 16);
        assert_eq!(x, 1920 - 380 - 16);
        assert_eq!(y, 1040 - 178 - 16);
    }

    #[test]
    fn place_centers_and_top() {
        let (x, y) = Position::Center.place(0, 0, 1920, 1040, 380, 178, 16);
        assert_eq!(x, (1920 - 380) / 2);
        assert_eq!(y, (1040 - 178) / 2);
        let (x, y) = Position::TopCenter.place(100, 50, 1920, 1040, 380, 178, 16);
        assert_eq!(x, 100 + (1920 - 380) / 2);
        assert_eq!(y, 50 + 16);
    }

    #[test]
    fn defaults_are_bottom_right_and_loud() {
        let settings = Settings::default();
        assert_eq!(settings.position, Position::BottomRight);
        assert!(settings.sound && settings.voice);
        assert_eq!(settings.voice_volume, 80);
    }

    #[test]
    fn error_alerts_are_off_by_default() {
        assert!(!Settings::default().notify_errors);
    }

    // ---------------- 忙碌阈值与回到对话清卡（1.3 第 1 / 3 条） ----------------

    #[test]
    fn small_task_and_back_to_chat_default_off_with_threshold_20() {
        let settings = Settings::default();
        // 两个开关都默认关：它们改变提醒的出现与消失方式，由用户显式打开。
        assert!(!settings.small_task_skip);
        assert!(!settings.back_to_chat_clear);
        // 阈值默认 20 秒（报告口径的竞品默认）。
        assert_eq!(settings.small_task_threshold_secs, 20);
    }

    #[test]
    fn small_task_threshold_clamps_to_known_tiers() {
        // 设置页分段按钮的 10/20/60 三档原样保留。
        for tier in [10, 20, 60] {
            assert_eq!(clamp_small_task_threshold_secs(tier), tier);
        }
        // 旁路送来的界外值回到默认 20 秒。
        for bad in [0, 1, 5, 15, 30, 45, 100] {
            assert_eq!(
                clamp_small_task_threshold_secs(bad),
                20,
                "{bad} 应回落到 20"
            );
        }
    }

    /// 旧版 settings.json 没有 notify_errors 字段：要能照常读出，且新开关取默认（关）。
    #[test]
    fn old_settings_file_still_parses() {
        let raw = r#"{
            "position": "top_left",
            "sound": false,
            "voice": true,
            "voice_volume": 55,
            "autostart": true
        }"#;
        let settings: Settings = serde_json::from_str(raw).expect("旧版设置文件应能解析");
        assert_eq!(settings.position, Position::TopLeft);
        assert!(!settings.sound);
        assert_eq!(settings.voice_volume, 55);
        assert!(settings.autostart);
        assert!(!settings.notify_errors);
        assert!(
            settings.sound_file.is_none(),
            "旧文件没有这一项，应回到系统默认音"
        );
    }

    /// 自定义提示音要能存进 settings.json 再读回来。
    #[test]
    fn custom_sound_roundtrip() {
        let mut settings = Settings::default();
        settings.sound_file = Some(r"C:\Users\me\AppData\Local\AgentBell\sounds\ding.mp3".into());
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.sound_file, settings.sound_file);
        assert!(raw.contains("sound_file"));
    }

    /// 本步新增的配置项：默认值、存盘读回、旧设置文件缺项时的兜底都要成立。
    #[test]
    fn new_sound_settings_roundtrip() {
        let settings = Settings::default();
        assert!(settings.voice_details, "语音念详情默认开");
        assert_eq!(settings.voice_scope, VoiceScope::All, "默认念全部提醒");
        assert!(settings.voice_id.is_none());
        assert_eq!(settings.voice_rate, -1, "语速默认沿用原有的略慢一档");
        assert!(settings.sound_file_completed.is_none());
        assert!(settings.sound_file_needs_input.is_none());
        assert!(settings.sound_file_error.is_none());
        assert!(!settings.quiet_enabled);
        assert_eq!(settings.quiet_start_min, 23 * 60);
        assert_eq!(settings.quiet_end_min, 8 * 60);
        assert!(!settings.dnd_enabled);
        assert_eq!(settings.dnd_start_min, 22 * 60);
        assert_eq!(settings.dnd_end_min, 7 * 60);
        assert!(!settings.dnd_hide_cards);
        assert!(settings.realert, "无人回应再喊一声默认开");

        let mut settings = Settings::default();
        settings.voice_scope = VoiceScope::ImportantOnly;
        settings.voice_id =
            Some(r"HKLM\SOFTWARE\Microsoft\Speech\Voices\Tokens\TTS_MS_ZH-CN_HUIHUI_11.0".into());
        settings.voice_rate = 5;
        settings.sound_file_needs_input = Some(r"C:\sounds\confirm.wav".into());
        settings.quiet_enabled = true;
        settings.dnd_enabled = true;
        settings.dnd_hide_cards = true;
        settings.realert = false;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.voice_scope, VoiceScope::ImportantOnly);
        assert!(parsed.voice_id.is_some());
        assert_eq!(parsed.voice_rate, 5);
        assert!(parsed.sound_file_needs_input.is_some());
        assert!(parsed.quiet_enabled && parsed.dnd_enabled && parsed.dnd_hide_cards);
        assert!(!parsed.realert);
    }

    /// 旧版 settings.json 缺新字段时各取默认值（原测试样本继续成立）。
    #[test]
    fn old_settings_file_gets_new_defaults() {
        let raw = r#"{
            "position": "bottom_left",
            "sound": true,
            "voice": false,
            "voice_volume": 40,
            "autostart": false
        }"#;
        let settings: Settings = serde_json::from_str(raw).expect("旧版设置文件应能解析");
        assert!(settings.voice_details);
        assert_eq!(settings.voice_scope, VoiceScope::All);
        assert_eq!(settings.voice_rate, -1);
        assert!(!settings.quiet_enabled && !settings.dnd_enabled);
        assert!(settings.realert);
        assert_eq!(settings.auto_hide_secs, 8, "停留时长默认 8 秒");
        assert!(!settings.needs_input_auto_hide, "待确认卡片默认常驻");
        assert_eq!(
            settings.normal_style,
            NormalStyle::Card,
            "普通级别默认弹完整卡片"
        );
        assert_eq!(
            settings.replay_mode,
            ReplayMode::Normal,
            "旧文件缺项时补发策略回到「重要全补、普通补 1 小时」"
        );
        assert_eq!(
            settings.notify_replay_window,
            NotifyReplayWindow::OneHour,
            "旧文件缺项时普通通报保留档回到最近 1 小时"
        );
        assert_eq!(
            settings.card_screen,
            CardScreen::FollowMouse,
            "旧文件缺项时卡片默认跟随鼠标"
        );
        assert_eq!(
            settings.sound_volume_mode,
            SoundVolumeMode::FollowSystem,
            "旧文件缺项时提示音默认跟随 Windows 音量"
        );
        assert_eq!(settings.sound_volume, 80);
    }

    // ---------------- 停留时长 / 待确认收起 / 提示形式（2.1 / 2.2 / 4.4） ----------------

    #[test]
    fn auto_hide_secs_accepts_only_known_steps() {
        assert_eq!(clamp_auto_hide_secs(0), 0, "0 表示不自动收起，合法");
        for secs in [5, 8, 15, 30] {
            assert_eq!(clamp_auto_hide_secs(secs), secs);
        }
        assert_eq!(clamp_auto_hide_secs(3), 8, "界外的值回到默认 8 秒");
        assert_eq!(clamp_auto_hide_secs(60), 8);
    }

    #[test]
    fn display_settings_roundtrip() {
        let mut settings = Settings::default();
        settings.auto_hide_secs = 30;
        settings.needs_input_auto_hide = true;
        settings.normal_style = NormalStyle::Bar;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.auto_hide_secs, 30);
        assert!(parsed.needs_input_auto_hide);
        assert_eq!(parsed.normal_style, NormalStyle::Bar);
        assert!(raw.contains("normal_style") && raw.contains("auto_hide_secs"));
    }

    // ---------------- 启动后补发积压提醒（2.9） ----------------

    #[test]
    fn replay_settings_roundtrip() {
        let settings = Settings::default();
        assert_eq!(
            settings.replay_mode,
            ReplayMode::Normal,
            "默认：重要全补、普通补 1 小时"
        );
        assert_eq!(settings.notify_replay_window, NotifyReplayWindow::OneHour);

        let mut settings = Settings::default();
        settings.replay_mode = ReplayMode::ImportantOnly;
        settings.notify_replay_window = NotifyReplayWindow::TwentyFourHours;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.replay_mode, ReplayMode::ImportantOnly);
        assert_eq!(
            parsed.notify_replay_window,
            NotifyReplayWindow::TwentyFourHours
        );

        let mut settings = Settings::default();
        settings.replay_mode = ReplayMode::None;
        settings.notify_replay_window = NotifyReplayWindow::Off;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.replay_mode, ReplayMode::None);
        assert_eq!(parsed.notify_replay_window, NotifyReplayWindow::Off);
    }

    /// 手改设置文件写进不认识的档位值时：整份设置解析不出来，读取时会整体回到
    /// 默认值启动（与位置等其他封闭选项的行为一致），程序不受影响。
    #[test]
    fn unknown_replay_value_falls_back_to_defaults() {
        let raw = r#"{
            "position": "top_left",
            "replay_mode": "bogus_mode"
        }"#;
        assert!(
            serde_json::from_str::<Settings>(raw).is_err(),
            "不认识的档位值应导致整份设置解析失败，由 load() 回到默认值兜底"
        );
        assert_eq!(Settings::default().replay_mode, ReplayMode::Normal);
        assert_eq!(
            Settings::default().notify_replay_window,
            NotifyReplayWindow::OneHour
        );
    }

    // ---------------- 卡片落点屏幕 / 提示音音量（2.3 / 2.4） ----------------

    #[test]
    fn screen_and_volume_settings_roundtrip() {
        let mut settings = Settings::default();
        settings.card_screen = CardScreen::Primary;
        settings.sound_volume_mode = SoundVolumeMode::Fixed;
        settings.sound_volume = 30;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.card_screen, CardScreen::Primary);
        assert_eq!(parsed.sound_volume_mode, SoundVolumeMode::Fixed);
        assert_eq!(parsed.sound_volume_value(), Some(30));
        assert!(raw.contains("card_screen") && raw.contains("sound_volume_mode"));
    }

    #[test]
    fn defaults_follow_mouse_and_windows_volume() {
        let settings = Settings::default();
        assert_eq!(
            settings.card_screen,
            CardScreen::FollowMouse,
            "默认跟随鼠标"
        );
        assert_eq!(
            settings.sound_volume_mode,
            SoundVolumeMode::FollowSystem,
            "音量默认跟随 Windows，不做额外衰减"
        );
        assert_eq!(settings.sound_volume, 80);
        assert_eq!(settings.sound_volume_value(), None);
    }

    /// 固定音量刻度钳在 1–100；跟随 Windows 档无论刻度是多少都不下发音量。
    #[test]
    fn sound_volume_value_clamps_and_follows_mode() {
        let mut s = Settings::default();
        s.sound_volume_mode = SoundVolumeMode::Fixed;
        s.sound_volume = 0;
        assert_eq!(s.sound_volume_value(), Some(1), "刻度最低 1");
        s.sound_volume = 200;
        assert_eq!(s.sound_volume_value(), Some(100), "刻度最高 100");
        s.sound_volume = 45;
        assert_eq!(s.sound_volume_value(), Some(45));
        s.sound_volume_mode = SoundVolumeMode::FollowSystem;
        assert_eq!(s.sound_volume_value(), None, "跟随 Windows 档不下发音量");
    }

    /// 手改设置文件写进不认识的屏幕/音量档位时与补发策略同一路数：
    /// 整份设置解析失败，由 load() 回到默认值兜底。
    #[test]
    fn unknown_screen_and_volume_values_fall_back_to_defaults() {
        let raw = r#"{ "card_screen": "side_screen", "sound_volume_mode": "louder" }"#;
        assert!(
            serde_json::from_str::<Settings>(raw).is_err(),
            "不认识的档位值应导致整份设置解析失败"
        );
        assert_eq!(Settings::default().card_screen, CardScreen::FollowMouse);
        assert_eq!(
            Settings::default().sound_volume_mode,
            SoundVolumeMode::FollowSystem
        );
    }

    /// Default 里不能有 I/O：serde 每次反序列化都会先构造一次默认值。
    /// 这里用「构造一万次几乎不耗时」的方式守住这条约束（旧实现在 Default 里起
    /// reg.exe，一万次要几分钟，这里早就超时了）。
    #[test]
    fn default_is_cheap_and_pure() {
        let started = std::time::Instant::now();
        let mut positions = 0;
        for _ in 0..10_000 {
            positions += Settings::default().position as u8 as usize;
        }
        assert!(positions > 0);
        assert!(
            started.elapsed() < std::time::Duration::from_millis(500),
            "Settings::default 不该做 I/O，耗时 {:?}",
            started.elapsed()
        );
    }

    // ---------------- 界面语言（第 2 波多语言） ----------------

    /// 语言档解析（纯逻辑）：固定档直接落到对应语言；「跟随系统」档原样采纳
    /// 传入的系统语言（探测在 crate::lang 带缓存，Default 与本解析零耗时零 I/O）。
    #[test]
    fn ui_language_resolves_to_effective_lang() {
        use agentbell_core::i18n::Lang;
        assert_eq!(UiLanguage::Auto.resolve(Lang::ZhTw), Lang::ZhTw);
        assert_eq!(UiLanguage::Auto.resolve(Lang::En), Lang::En);
        assert_eq!(UiLanguage::Auto.resolve(Lang::ZhCn), Lang::ZhCn);
        assert_eq!(UiLanguage::Auto.resolve(Lang::Ja), Lang::Ja);
        assert_eq!(UiLanguage::Auto.resolve(Lang::Es), Lang::Es);
        // 固定档无视系统语言。
        assert_eq!(UiLanguage::ZhCn.resolve(Lang::En), Lang::ZhCn);
        assert_eq!(UiLanguage::ZhTw.resolve(Lang::ZhCn), Lang::ZhTw);
        assert_eq!(UiLanguage::En.resolve(Lang::ZhTw), Lang::En);
        assert_eq!(UiLanguage::Ja.resolve(Lang::En), Lang::Ja);
        assert_eq!(UiLanguage::Es.resolve(Lang::ZhTw), Lang::Es);
        // Default 只落档位、不探测。
        assert_eq!(Settings::default().ui_language, UiLanguage::Auto);
    }

    /// 旧配置兼容与往返（第 2 波）：旧版 settings.json 没有 ui_language 字段
    /// 照常解析并落到「跟随系统」；固定档存盘再读保持所选语言；存盘代号
    /// 与窗口推送共用同一写法。
    #[test]
    fn ui_language_is_backward_compatible_and_roundtrips() {
        // 旧版文件（没有语言字段）缺省落 Auto。
        let old = r#"{"position":"bottom_right","sound":true,"voice":true,"voice_volume":80}"#;
        let parsed: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(parsed.ui_language, UiLanguage::Auto);
        // 整份空 JSON（其余字段全默认）同样落 Auto。
        let empty: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(empty.ui_language, UiLanguage::Auto);
        // 固定档往返 + 存盘代号（serde snake_case：auto / zh_cn / zh_tw / en / ja / es，
        // 与窗口推送用的 Lang::code 一一对应）。
        for (code, lang) in [
            ("auto", UiLanguage::Auto),
            ("zh_cn", UiLanguage::ZhCn),
            ("zh_tw", UiLanguage::ZhTw),
            ("en", UiLanguage::En),
            ("ja", UiLanguage::Ja),
            ("es", UiLanguage::Es),
        ] {
            let settings = Settings {
                ui_language: lang,
                ..Settings::default()
            };
            let json = serde_json::to_string(&settings).unwrap();
            assert!(
                json.contains(&format!(r#""ui_language":"{code}""#)),
                "{json}"
            );
            let back: Settings = serde_json::from_str(&json).unwrap();
            assert_eq!(back.ui_language, lang);
        }
    }

    /// 自启失败原因的三语文案（第 2 波）：缺后台文件与平台不支持两档各有
    /// 三语句子；系统命令原文按「失败：原文」句式拼入不翻译。
    #[test]
    fn autostart_errors_have_three_language_variant() {
        use agentbell_core::i18n::Lang;
        for lang in Lang::all() {
            let missing = autostart_error_text(AutostartFailure::BackendMissing, lang);
            let unsupported = autostart_error_text(AutostartFailure::Unsupported, lang);
            match lang {
                Lang::ZhCn => {
                    assert_eq!(missing, "找不到后台程序文件");
                    assert!(unsupported.contains("docs/zh-CN/cross-platform.md"));
                }
                Lang::ZhTw => {
                    assert_eq!(missing, "找不到背景程式檔案");
                    assert!(!missing.contains('后'), "繁中不得混入简体字形：{missing}");
                }
                Lang::En => {
                    assert_eq!(missing, "The background executable was not found");
                    assert!(
                        unsupported.to_lowercase().contains("startup"),
                        "{unsupported}"
                    );
                }
                Lang::Ja => {
                    assert_eq!(missing, "バックグラウンド実行ファイルが見つかりません");
                    assert!(unsupported.contains("自動起動"), "{unsupported}");
                }
                Lang::Es => {
                    assert_eq!(missing, "No se encontró el ejecutable en segundo plano");
                    assert!(
                        unsupported.to_lowercase().contains("inicio automático"),
                        "{unsupported}"
                    );
                }
            }
            let system = autostart_error_text(AutostartFailure::System("reg failed".into()), lang);
            assert!(system.contains("reg failed"), "{lang:?}: {system}");
        }
    }

    // ---------------- 按助手区分声音 / 按助手关闭提醒（3.4 / 2.7） ----------------

    #[test]
    fn agent_settings_roundtrip() {
        let settings = Settings::default();
        assert!(
            settings.agent_sound_files.is_empty(),
            "助手专属音默认一个都没有"
        );
        assert!(settings.muted_agents.is_empty(), "助手提醒默认全开");

        let mut settings = Settings::default();
        settings
            .agent_sound_files
            .insert("zcode".into(), r"C:\sounds\zcode.wav".into());
        settings.muted_agents.push("codex".into());
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            parsed.agent_sound_files.get("zcode").map(String::as_str),
            Some(r"C:\sounds\zcode.wav")
        );
        assert_eq!(parsed.muted_agents, vec!["codex".to_string()]);
    }

    /// 旧版 settings.json 缺这两个字段时各取默认：专属音没有、提醒全开。
    #[test]
    fn old_settings_file_gets_agent_defaults() {
        let raw = r#"{ "position": "top_left", "sound": true }"#;
        let settings: Settings = serde_json::from_str(raw).expect("旧版设置文件应能解析");
        assert!(settings.agent_sound_files.is_empty());
        assert!(settings.muted_agents.is_empty());
    }

    // ---------------- 全屏静音 / 离席语音抑制（3.5 / 1.3-2） ----------------

    #[test]
    fn fullscreen_and_presence_settings_default_off() {
        let settings = Settings::default();
        assert!(!settings.fullscreen_mute, "全屏时自动静音默认关");
        assert!(
            !settings.presence_voice_suppress,
            "有人敲键盘时不出语音默认关"
        );
        assert_eq!(settings.presence_idle_mins, 3, "离席阈值默认 3 分钟");
    }

    #[test]
    fn fullscreen_and_presence_settings_roundtrip() {
        let mut settings = Settings::default();
        settings.fullscreen_mute = true;
        settings.presence_voice_suppress = true;
        settings.presence_idle_mins = 10;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert!(parsed.fullscreen_mute);
        assert!(parsed.presence_voice_suppress);
        assert_eq!(parsed.presence_idle_mins, 10);
        assert!(raw.contains("fullscreen_mute") && raw.contains("presence_idle_mins"));
    }

    #[test]
    fn old_settings_file_gets_fullscreen_and_presence_defaults() {
        let raw = r#"{ "position": "bottom_center", "sound": true, "voice": true }"#;
        let settings: Settings = serde_json::from_str(raw).expect("旧版设置文件应能解析");
        assert!(!settings.fullscreen_mute);
        assert!(!settings.presence_voice_suppress);
        assert_eq!(settings.presence_idle_mins, 3);
    }

    #[test]
    fn presence_idle_mins_accepts_only_known_steps() {
        for mins in [1, 3, 5, 10] {
            assert_eq!(clamp_presence_idle_mins(mins), mins);
        }
        assert_eq!(clamp_presence_idle_mins(0), 3, "界外的值回到默认 3 分钟");
        assert_eq!(clamp_presence_idle_mins(2), 3);
        assert_eq!(clamp_presence_idle_mins(60), 3);
    }

    // ---------------- 常驻提醒指示三件套（4.1 / 4.2 / 4.5） ----------------

    #[test]
    fn indicator_defaults_keep_current_behavior() {
        let settings = Settings::default();
        assert!(
            settings.indicator_tray_badge,
            "托盘角标默认开（现状行为不变）"
        );
        assert!(!settings.indicator_edge_glow, "边缘光晕默认关");
        assert!(!settings.indicator_capsule, "悬浮胶囊默认关");
    }

    #[test]
    fn indicator_switches_roundtrip() {
        let mut settings = Settings::default();
        settings.indicator_tray_badge = false;
        settings.indicator_edge_glow = true;
        settings.indicator_capsule = true;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert!(!parsed.indicator_tray_badge);
        assert!(parsed.indicator_edge_glow);
        assert!(parsed.indicator_capsule);
        assert!(raw.contains("indicator_edge_glow") && raw.contains("indicator_capsule"));
    }

    /// 旧版 settings.json 缺这三个字段时各取默认：角标开、光晕与胶囊关，
    /// 与「默认只开托盘角标」的现状行为一致。
    #[test]
    fn old_settings_file_gets_indicator_defaults() {
        let raw = r#"{ "position": "bottom_right", "sound": true, "voice": true }"#;
        let settings: Settings = serde_json::from_str(raw).expect("旧版设置文件应能解析");
        assert!(settings.indicator_tray_badge);
        assert!(!settings.indicator_edge_glow);
        assert!(!settings.indicator_capsule);
    }

    // ---------------- 全屏聚焦遮罩 / 提醒形式（4.7 / 4.3） ----------------

    #[test]
    fn mask_and_alert_style_defaults() {
        let settings = Settings::default();
        assert!(
            !settings.mask_enabled,
            "超时全屏提醒默认关（最后一级干预慎用）"
        );
        assert_eq!(settings.mask_timeout_mins, 5, "超时档默认 5 分钟");
        assert_eq!(
            settings.alert_style,
            AlertStyle::Card,
            "提醒形式默认弹卡片（现状）"
        );
    }

    #[test]
    fn mask_and_alert_style_roundtrip() {
        let mut settings = Settings::default();
        settings.mask_enabled = true;
        settings.mask_timeout_mins = 3;
        settings.alert_style = AlertStyle::SystemNotification;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert!(parsed.mask_enabled);
        assert_eq!(parsed.mask_timeout_mins, 3);
        assert_eq!(parsed.alert_style, AlertStyle::SystemNotification);
        assert!(raw.contains("mask_enabled") && raw.contains("alert_style"));
    }

    #[test]
    fn mask_timeout_mins_accepts_only_known_steps() {
        for mins in [3, 5, 10] {
            assert_eq!(clamp_mask_timeout_mins(mins), mins);
        }
        assert_eq!(clamp_mask_timeout_mins(0), 5, "界外的值回到默认 5 分钟");
        assert_eq!(clamp_mask_timeout_mins(4), 5);
        assert_eq!(clamp_mask_timeout_mins(30), 5);
    }

    /// 旧版 settings.json 缺这几个字段时各取默认：遮罩关、5 分钟档、弹卡片。
    #[test]
    fn old_settings_file_gets_mask_and_style_defaults() {
        let raw = r#"{ "position": "top_center", "sound": true, "voice": true }"#;
        let settings: Settings = serde_json::from_str(raw).expect("旧版设置文件应能解析");
        assert!(!settings.mask_enabled);
        assert_eq!(settings.mask_timeout_mins, 5);
        assert_eq!(settings.alert_style, AlertStyle::Card);
    }

    // ---------------- 同类提醒冷却（1.3 第 9 条） ----------------

    #[test]
    fn repeat_cooldown_defaults_to_off() {
        assert_eq!(
            Settings::default().repeat_cooldown,
            RepeatCooldown::Off,
            "同类提醒冷却默认关，保持 5 秒连发合并的现状行为"
        );
    }

    #[test]
    fn repeat_cooldown_roundtrip() {
        let mut settings = Settings::default();
        settings.repeat_cooldown = RepeatCooldown::OneMinute;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.repeat_cooldown, RepeatCooldown::OneMinute);
        assert!(raw.contains("repeat_cooldown"));

        let mut settings = Settings::default();
        settings.repeat_cooldown = RepeatCooldown::FiveMinutes;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.repeat_cooldown, RepeatCooldown::FiveMinutes);
    }

    /// 手改设置文件写进不认识的冷却档位时与其他封闭选项同一路数：
    /// 整份设置解析失败，由 load() 回到默认值兜底（关）。
    #[test]
    fn unknown_repeat_cooldown_value_falls_back_to_defaults() {
        let raw = r#"{ "position": "top_left", "repeat_cooldown": "ten_minutes" }"#;
        assert!(
            serde_json::from_str::<Settings>(raw).is_err(),
            "不认识的档位值应导致整份设置解析失败，由 load() 回到默认值兜底"
        );
        assert_eq!(Settings::default().repeat_cooldown, RepeatCooldown::Off);

        // 旧版设置文件没有这一项时取默认（关）。
        let settings: Settings =
            serde_json::from_str(r#"{ "position": "bottom_left", "sound": true }"#)
                .expect("旧版设置文件应能解析");
        assert_eq!(settings.repeat_cooldown, RepeatCooldown::Off);
    }

    // ---------------- 配额用量告警（1.3 第 5 条） ----------------

    #[test]
    fn usage_alert_defaults_off_with_5_minute_poll() {
        let settings = Settings::default();
        assert!(!settings.usage_alert, "配额用量告警默认关");
        assert_eq!(settings.usage_poll_mins, 5, "检查间隔默认 5 分钟");

        // 旧版设置文件缺这两个字段时各取默认。
        let settings: Settings =
            serde_json::from_str(r#"{ "position": "top_center", "sound": true }"#)
                .expect("旧版设置文件应能解析");
        assert!(!settings.usage_alert);
        assert_eq!(settings.usage_poll_mins, 5);
    }

    #[test]
    fn usage_alert_settings_roundtrip() {
        let mut settings = Settings::default();
        settings.usage_alert = true;
        settings.usage_poll_mins = 30;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert!(parsed.usage_alert);
        assert_eq!(parsed.usage_poll_mins, 30);
        assert!(raw.contains("usage_alert") && raw.contains("usage_poll_mins"));
    }

    #[test]
    fn usage_poll_mins_accepts_only_known_steps() {
        for mins in [5, 15, 30] {
            assert_eq!(clamp_usage_poll_mins(mins), mins);
        }
        assert_eq!(clamp_usage_poll_mins(0), 5, "界外的值回到默认 5 分钟");
        assert_eq!(clamp_usage_poll_mins(1), 5);
        assert_eq!(clamp_usage_poll_mins(60), 5);
    }

    /// 两档阈值与盯守窗口（本次任务 1/2）：默认 20/10、都盯，全部与改动前的
    /// 现状行为一致；旧版设置文件缺字段时同样各取默认。
    #[test]
    fn usage_tiers_and_scope_defaults_keep_current_behavior() {
        let settings = Settings::default();
        assert_eq!(settings.usage_tier1, 20, "第一档阈值默认 20%");
        assert_eq!(settings.usage_tier2, 10, "第二档阈值默认 10%");
        assert_eq!(
            settings.usage_scope,
            UsageWindowScope::All,
            "盯守窗口默认都盯（现状行为）"
        );

        // 旧版设置文件缺这三个字段时各取默认。
        let settings: Settings =
            serde_json::from_str(r#"{ "position": "top_center", "sound": true }"#)
                .expect("旧版设置文件应能解析");
        assert_eq!(settings.usage_tier1, 20);
        assert_eq!(settings.usage_tier2, 10);
        assert_eq!(settings.usage_scope, UsageWindowScope::All);
    }

    #[test]
    fn usage_tiers_and_scope_roundtrip() {
        let mut settings = Settings::default();
        settings.usage_tier1 = 30;
        settings.usage_tier2 = 15;
        settings.usage_scope = UsageWindowScope::Weekly;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.usage_tier1, 30);
        assert_eq!(parsed.usage_tier2, 15);
        assert_eq!(parsed.usage_scope, UsageWindowScope::Weekly);
        assert!(
            raw.contains("usage_tier1")
                && raw.contains("usage_tier2")
                && raw.contains("usage_scope")
        );

        let mut settings = Settings::default();
        settings.usage_scope = UsageWindowScope::FiveHour;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.usage_scope, UsageWindowScope::FiveHour);
    }

    /// 阈值校验与回落（本次任务 1）：合法档原样保留；任一档界外各自回落默认
    /// 20/10；第二档不低于第一档的冲突组合也按同一套口径回落，
    /// 「第二档 < 第一档」在任何输入下都成立。
    #[test]
    fn usage_tiers_clamp_keeps_second_below_first() {
        // 默认档原样保留。
        assert_eq!(clamp_usage_tiers(20, 10), (20, 10));
        // 合法自定档原样保留（含贴边的 6/5 与 50/49）。
        assert_eq!(clamp_usage_tiers(30, 15), (30, 15));
        assert_eq!(clamp_usage_tiers(50, 49), (50, 49));
        assert_eq!(clamp_usage_tiers(6, 5), (6, 5));
        assert_eq!(clamp_usage_tiers(11, 10), (11, 10));
        // 第一档界外回落默认 20；第二档合法且低于 20 时保留。
        assert_eq!(clamp_usage_tiers(4, 15), (20, 15));
        assert_eq!(clamp_usage_tiers(51, 18), (20, 18));
        assert_eq!(clamp_usage_tiers(0, 0), (20, 10));
        assert_eq!(clamp_usage_tiers(100, 100), (20, 10));
        // 第二档界外（或与第一档持平/更高）回落默认 10。
        assert_eq!(clamp_usage_tiers(30, 51), (30, 10));
        assert_eq!(clamp_usage_tiers(30, 30), (30, 10));
        assert_eq!(clamp_usage_tiers(12, 99), (12, 10));
        assert_eq!(clamp_usage_tiers(50, 50), (50, 10));
        // 极端组合：第一档 5–10 时第二档的默认 10 压不住「低于第一档」，
        // 整对一起回落默认 20/10。
        assert_eq!(clamp_usage_tiers(8, 99), (20, 10));
        assert_eq!(clamp_usage_tiers(5, 4), (20, 10));
        assert_eq!(clamp_usage_tiers(10, 10), (20, 10));
    }

    /// 手改设置文件写进不认识的盯守档位时与其他封闭选项同一路数：
    /// 整份设置解析失败，由 load() 回到默认值兜底（都盯）。
    #[test]
    fn unknown_usage_scope_value_falls_back_to_defaults() {
        let raw = r#"{ "position": "top_left", "usage_scope": "only_daily" }"#;
        assert!(
            serde_json::from_str::<Settings>(raw).is_err(),
            "不认识的档位值应导致整份设置解析失败"
        );
        assert_eq!(Settings::default().usage_scope, UsageWindowScope::All);
    }

    // ---------------- 自动识别终端窗口（1.3 组 1 第 4 条） ----------------

    #[test]
    fn auto_detect_terminal_defaults_on_and_roundtrips() {
        // 默认开：识别是「打开窗口」档的默认增强，认不准会按现有规则退到目录。
        assert!(Settings::default().auto_detect_terminal);

        let mut settings = Settings::default();
        settings.auto_detect_terminal = false;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert!(!parsed.auto_detect_terminal);
        assert!(raw.contains("auto_detect_terminal"));

        // 旧版设置文件没有这一项时取默认（开）。
        let settings: Settings =
            serde_json::from_str(r#"{ "position": "top_left", "sound": true }"#)
                .expect("旧版设置文件应能解析");
        assert!(settings.auto_detect_terminal);
    }

    // ---------------- 时段/全屏重要例外、重呼节奏、连响报警阈值（本次任务 1–4） ----------------

    #[test]
    fn bypass_and_threshold_defaults_keep_current_behavior() {
        let settings = Settings::default();
        // 两个例外开关都默认关：免打扰/全屏时段内一律无声是现状行为。
        assert!(!settings.dnd_important_bypass, "时段内重要例外默认关");
        assert!(!settings.fullscreen_important_bypass, "全屏重要例外默认关");
        // 重呼节奏默认「标准」＝现状写死的 30 秒/2 分钟/3 轮。
        assert_eq!(settings.realert_pace, RealertPace::Standard);
        // 连响报警阈值默认 5 次＝现状写死的阈值。
        assert_eq!(settings.rapid_repeat_threshold, 5);
    }

    #[test]
    fn bypass_and_realert_pace_roundtrip() {
        let mut settings = Settings::default();
        settings.dnd_important_bypass = true;
        settings.fullscreen_important_bypass = true;
        settings.realert_pace = RealertPace::Persistent;
        settings.rapid_repeat_threshold = 3;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert!(parsed.dnd_important_bypass);
        assert!(parsed.fullscreen_important_bypass);
        assert_eq!(parsed.realert_pace, RealertPace::Persistent);
        assert_eq!(parsed.rapid_repeat_threshold, 3);
        assert!(
            raw.contains("dnd_important_bypass")
                && raw.contains("fullscreen_important_bypass")
                && raw.contains("realert_pace")
                && raw.contains("rapid_repeat_threshold")
        );
    }

    #[test]
    fn rapid_repeat_threshold_accepts_only_known_steps() {
        for count in [3, 5, 10] {
            assert_eq!(clamp_rapid_repeat_threshold(count), count);
        }
        assert_eq!(clamp_rapid_repeat_threshold(0), 5, "界外的值回到默认 5 次");
        assert_eq!(clamp_rapid_repeat_threshold(4), 5);
        assert_eq!(clamp_rapid_repeat_threshold(20), 5);
    }

    #[test]
    fn old_settings_file_gets_bypass_and_pace_defaults() {
        // 旧版 settings.json 缺这几个字段时各取默认：例外全关、节奏标准、阈值 5。
        let raw = r#"{ "position": "center", "sound": true, "voice": true }"#;
        let settings: Settings = serde_json::from_str(raw).expect("旧版设置文件应能解析");
        assert!(!settings.dnd_important_bypass);
        assert!(!settings.fullscreen_important_bypass);
        assert_eq!(settings.realert_pace, RealertPace::Standard);
        assert_eq!(settings.rapid_repeat_threshold, 5);
    }

    /// 手改设置文件写进不认识的节奏档位时与其他封闭选项同一路数：
    /// 整份设置解析失败，由 load() 回到默认值兜底（标准档）。
    #[test]
    fn unknown_realert_pace_value_falls_back_to_defaults() {
        let raw = r#"{ "position": "top_left", "realert_pace": "aggressive" }"#;
        assert!(
            serde_json::from_str::<Settings>(raw).is_err(),
            "不认识的档位值应导致整份设置解析失败"
        );
        assert_eq!(Settings::default().realert_pace, RealertPace::Standard);
    }

    // ---------------- 形态细节三项：横条停留 / 胶囊位置 / 提醒界面主题 ----------------

    #[test]
    fn bar_linger_secs_accepts_only_known_steps() {
        // 设置页分段按钮的 3/5/8 三档原样保留。
        for secs in [3, 5, 8] {
            assert_eq!(clamp_bar_linger_secs(secs), secs);
        }
        // 旁路送来的界外值回到默认 5 秒（与原有写死的滑走时长一致）。
        assert_eq!(clamp_bar_linger_secs(0), 5, "界外的值回到默认 5 秒");
        assert_eq!(clamp_bar_linger_secs(4), 5);
        assert_eq!(clamp_bar_linger_secs(15), 5);
    }

    #[test]
    fn capsule_position_maps_to_grid_corners() {
        // 四个档位一一对应到弹窗九宫格的四个角：贴边与留白逻辑全部沿用现状写法。
        assert_eq!(
            CapsulePosition::BottomRight.to_position(),
            Position::BottomRight
        );
        assert_eq!(CapsulePosition::TopRight.to_position(), Position::TopRight);
        assert_eq!(
            CapsulePosition::BottomLeft.to_position(),
            Position::BottomLeft
        );
        assert_eq!(CapsulePosition::TopLeft.to_position(), Position::TopLeft);
    }

    #[test]
    fn place_capsule_corners_keep_margin_anchoring() {
        // 140×36 的胶囊在 1920×1040 工作区、16 边距下四个角的落点：
        // 右下＝现状行为（右下角收紧），其余三角按九宫格同一套公式安放。
        let (wx, wy, ww, wh, cw, ch, m) = (0, 0, 1920, 1040, 140, 36, 16);
        let (x, y) = Position::BottomRight.place(wx, wy, ww, wh, cw, ch, m);
        assert_eq!((x, y), (ww - cw - m, wh - ch - m));
        let (x, y) = Position::TopRight.place(wx, wy, ww, wh, cw, ch, m);
        assert_eq!((x, y), (ww - cw - m, m));
        let (x, y) = Position::BottomLeft.place(wx, wy, ww, wh, cw, ch, m);
        assert_eq!((x, y), (m, wh - ch - m));
        let (x, y) = Position::TopLeft.place(wx, wy, ww, wh, cw, ch, m);
        assert_eq!((x, y), (m, m));
    }

    #[test]
    fn form_detail_defaults_keep_current_behavior() {
        let settings = Settings::default();
        // 横条停留默认 5 秒＝原有写死的滑走时长；胶囊默认右下角；主题默认跟随系统。
        assert_eq!(settings.bar_linger_secs, 5);
        assert_eq!(settings.capsule_position, CapsulePosition::BottomRight);
        assert_eq!(settings.ui_theme, UiTheme::FollowSystem);
    }

    #[test]
    fn form_detail_settings_roundtrip() {
        let mut settings = Settings::default();
        settings.bar_linger_secs = 3;
        settings.capsule_position = CapsulePosition::TopLeft;
        settings.ui_theme = UiTheme::Dark;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.bar_linger_secs, 3);
        assert_eq!(parsed.capsule_position, CapsulePosition::TopLeft);
        assert_eq!(parsed.ui_theme, UiTheme::Dark);
        assert!(
            raw.contains("bar_linger_secs")
                && raw.contains("capsule_position")
                && raw.contains("ui_theme")
        );

        let mut settings = Settings::default();
        settings.bar_linger_secs = 8;
        settings.capsule_position = CapsulePosition::TopRight;
        settings.ui_theme = UiTheme::Light;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.bar_linger_secs, 8);
        assert_eq!(parsed.capsule_position, CapsulePosition::TopRight);
        assert_eq!(parsed.ui_theme, UiTheme::Light);
    }

    /// 旧版 settings.json 缺这三个字段时各取默认：5 秒、右下角、跟随系统，
    /// 与「所有新设置默认值保持现状行为」一致。
    #[test]
    fn old_settings_file_gets_form_detail_defaults() {
        let raw = r#"{ "position": "top_left", "sound": true, "voice": true }"#;
        let settings: Settings = serde_json::from_str(raw).expect("旧版设置文件应能解析");
        assert_eq!(settings.bar_linger_secs, 5);
        assert_eq!(settings.capsule_position, CapsulePosition::BottomRight);
        assert_eq!(settings.ui_theme, UiTheme::FollowSystem);
    }

    /// 手改设置文件写进不认识的胶囊位置/主题档位时与其他封闭选项同一路数：
    /// 整份设置解析失败，由 load() 回到默认值兜底。
    #[test]
    fn unknown_form_detail_values_fall_back_to_defaults() {
        let raw = r#"{
            "position": "top_left",
            "capsule_position": "left_center",
            "ui_theme": "sepia"
        }"#;
        assert!(
            serde_json::from_str::<Settings>(raw).is_err(),
            "不认识的档位值应导致整份设置解析失败"
        );
        assert_eq!(
            Settings::default().capsule_position,
            CapsulePosition::BottomRight
        );
        assert_eq!(Settings::default().ui_theme, UiTheme::FollowSystem);
    }

    // ---------------- 点击卡片动作 / 确认二次点击（本次任务 1/2） ----------------

    #[test]
    fn card_click_and_ack_double_defaults_keep_current_behavior() {
        let settings = Settings::default();
        // 点击卡片默认「打开对话」：与右下角跳转按钮的现状行为一致。
        assert_eq!(settings.card_click_action, CardClickAction::Session);
        // 「知道了」默认一次点击即清卡（现状行为），二次确认由用户显式打开。
        assert!(!settings.ack_double_click);
    }

    #[test]
    fn card_click_and_ack_double_roundtrip() {
        let mut settings = Settings::default();
        settings.card_click_action = CardClickAction::Workspace;
        settings.ack_double_click = true;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.card_click_action, CardClickAction::Workspace);
        assert!(parsed.ack_double_click);
        assert!(raw.contains("card_click_action") && raw.contains("ack_double_click"));

        let mut settings = Settings::default();
        settings.card_click_action = CardClickAction::Ack;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.card_click_action, CardClickAction::Ack);
    }

    /// 旧版 settings.json 缺这两个字段时各取默认：打开对话、一次点击即确认。
    #[test]
    fn old_settings_file_gets_card_click_defaults() {
        let raw = r#"{ "position": "bottom_right", "sound": true, "voice": true }"#;
        let settings: Settings = serde_json::from_str(raw).expect("旧版设置文件应能解析");
        assert_eq!(settings.card_click_action, CardClickAction::Session);
        assert!(!settings.ack_double_click);
    }

    /// 手改设置文件写进不认识的点击档位时与其他封闭选项同一路数：
    /// 整份设置解析失败，由 load() 回到默认值兜底。
    #[test]
    fn unknown_card_click_value_falls_back_to_defaults() {
        let raw = r#"{ "position": "top_left", "card_click_action": "minimize" }"#;
        assert!(
            serde_json::from_str::<Settings>(raw).is_err(),
            "不认识的档位值应导致整份设置解析失败"
        );
        assert_eq!(
            Settings::default().card_click_action,
            CardClickAction::Session
        );
    }

    // ---------------- 历史保留与脱敏（本次任务 1/2） ----------------

    /// 三项新设置的默认值全部保持现状行为：留底开、保留 7 天、说明完整。
    /// 旧版设置文件缺字段时同样各取默认。
    #[test]
    fn history_privacy_defaults_keep_current_behavior() {
        let settings = Settings::default();
        assert!(settings.history_keep, "保留提醒历史默认开（现状行为）");
        assert_eq!(settings.history_keep_days, 7, "保留天数默认 7 天");
        assert_eq!(
            settings.history_message_truncate,
            HistoryMessageTruncate::Full,
            "留底说明默认完整（现状行为）"
        );

        // 旧版设置文件缺这三个字段时各取默认。
        let settings: Settings =
            serde_json::from_str(r#"{ "position": "top_left", "sound": true }"#)
                .expect("旧版设置文件应能解析");
        assert!(settings.history_keep);
        assert_eq!(settings.history_keep_days, 7);
        assert_eq!(
            settings.history_message_truncate,
            HistoryMessageTruncate::Full
        );
    }

    #[test]
    fn history_privacy_roundtrip() {
        let mut settings = Settings::default();
        settings.history_keep = false;
        settings.history_keep_days = 30;
        settings.history_message_truncate = HistoryMessageTruncate::Chars50;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert!(!parsed.history_keep);
        assert_eq!(parsed.history_keep_days, 30);
        assert_eq!(
            parsed.history_message_truncate,
            HistoryMessageTruncate::Chars50
        );
        assert!(
            raw.contains("history_keep")
                && raw.contains("history_keep_days")
                && raw.contains("history_message_truncate")
        );
    }

    #[test]
    fn history_keep_days_accepts_only_known_steps() {
        // 设置页分段按钮的 3/7/30 三档原样保留。
        for days in [3, 7, 30] {
            assert_eq!(clamp_history_keep_days(days), days);
        }
        // 旁路送来的界外值回到默认 7 天。
        assert_eq!(clamp_history_keep_days(0), 7, "界外的值回到默认 7 天");
        assert_eq!(clamp_history_keep_days(1), 7);
        assert_eq!(clamp_history_keep_days(60), 7);
    }

    /// 留底说明截断纯逻辑（本次任务 2）：完整原样；100/50 按字数截前缀
    /// （中英文都按字算）；只留类型清空；说明本身比档位短时不凑数。
    #[test]
    fn history_message_truncate_steps() {
        use HistoryMessageTruncate::{Chars100, Chars50, Full, TypeOnly};
        let long = "字".repeat(300);
        assert_eq!(
            Full.apply_to_message(&long).chars().count(),
            300,
            "完整原样"
        );
        assert_eq!(Chars100.apply_to_message(&long).chars().count(), 100);
        assert_eq!(Chars50.apply_to_message(&long).chars().count(), 50);
        assert_eq!(TypeOnly.apply_to_message(&long), "", "只留类型说明清空");

        // 中英文混排按字数算：50 字档取前 50 个字符，不是前 50 个字节。
        let mixed = format!("{}{}", "ab".repeat(30), "字".repeat(30));
        let cut = Chars50.apply_to_message(&mixed);
        assert_eq!(cut.chars().count(), 50);
        assert_eq!(cut, "ab".repeat(25), "截前缀不裁半个字");

        // 说明比档位短：原样保留，不截也不补。
        let short = "短说明";
        assert_eq!(Chars50.apply_to_message(short), short);
    }

    /// 手改设置文件写进不认识的截断档位时与其他封闭选项同一路数：
    /// 整份设置解析失败，由 load() 回到默认值兜底（完整）。
    #[test]
    fn unknown_history_truncate_value_falls_back_to_defaults() {
        let raw = r#"{ "position": "top_left", "history_message_truncate": "chars_20" }"#;
        assert!(
            serde_json::from_str::<Settings>(raw).is_err(),
            "不认识的档位值应导致整份设置解析失败"
        );
        assert_eq!(
            Settings::default().history_message_truncate,
            HistoryMessageTruncate::Full
        );
    }

    // ---------------- 全局快捷键（本批） ----------------

    /// 三个快捷键动作默认全部不启用、不绑定：一个键都不占，现状行为不变。
    /// 旧版设置文件缺这三个字段时同样各取默认。
    #[test]
    fn hotkey_defaults_all_off_and_unbound() {
        let settings = Settings::default();
        for (name, binding) in [
            ("open_list", settings.hotkey_open_list),
            ("toggle_pause", settings.hotkey_toggle_pause),
            ("toggle_mute", settings.hotkey_toggle_mute),
        ] {
            assert!(!binding.enabled, "{name} 默认不启用");
            assert_eq!(binding.combo, HotkeyCombo::None, "{name} 默认不绑定");
        }

        let settings: Settings =
            serde_json::from_str(r#"{ "position": "top_left", "sound": true }"#)
                .expect("旧版设置文件应能解析");
        assert!(!settings.hotkey_open_list.enabled);
        assert_eq!(settings.hotkey_open_list.combo, HotkeyCombo::None);
        assert!(!settings.hotkey_toggle_pause.enabled);
        assert!(!settings.hotkey_toggle_mute.enabled);
    }

    /// 绑定设置存盘读回；键位档位是封闭枚举，写进不认识的值时整份设置
    /// 解析失败，由 load() 回到默认值兜底（全部不绑定）。
    #[test]
    fn hotkey_binding_roundtrip() {
        let mut settings = Settings::default();
        settings.hotkey_open_list = HotkeyBinding {
            enabled: true,
            combo: HotkeyCombo::CtrlAltB,
        };
        settings.hotkey_toggle_pause = HotkeyBinding {
            enabled: true,
            combo: HotkeyCombo::CtrlAltSpace,
        };
        let raw = serde_json::to_string(&settings).unwrap();
        assert!(raw.contains("hotkey_open_list") && raw.contains("ctrl_alt_b"));
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.hotkey_open_list.combo, HotkeyCombo::CtrlAltB);
        assert!(parsed.hotkey_open_list.enabled);
        assert_eq!(parsed.hotkey_toggle_pause.combo, HotkeyCombo::CtrlAltSpace);

        let raw = r#"{ "position": "top_left", "hotkey_open_list": { "enabled": true, "combo": "ctrl_alt_q" } }"#;
        assert!(
            serde_json::from_str::<Settings>(raw).is_err(),
            "不认识的键位档位应导致整份设置解析失败"
        );

        // 绑定对象缺字段（手改文件只写了一半）时各字段取默认，不整份报废。
        let settings: Settings = serde_json::from_str(
            r#"{ "position": "top_left", "hotkey_open_list": { "enabled": true } }"#,
        )
        .expect("缺 combo 字段的绑定应能解析");
        assert!(settings.hotkey_open_list.enabled);
        assert_eq!(settings.hotkey_open_list.combo, HotkeyCombo::None);
    }

    /// 各键位档换算出的键位描述都能被快捷键插件解析成有效的系统键位，
    /// 且不同档解析出的键位标识互不相同（下拉里不存在两个档是同一个键）。
    #[test]
    fn hotkey_combos_map_to_distinct_plugin_shortcuts() {
        use std::str::FromStr;
        use tauri_plugin_global_shortcut::Shortcut;

        let combos = [
            HotkeyCombo::CtrlAltB,
            HotkeyCombo::CtrlAltP,
            HotkeyCombo::CtrlAltM,
            HotkeyCombo::CtrlAltJ,
            HotkeyCombo::CtrlAltK,
            HotkeyCombo::CtrlAltH,
            HotkeyCombo::CtrlAltSpace,
            HotkeyCombo::CtrlShiftSpace,
        ];
        let mut ids = Vec::new();
        for combo in combos {
            let text = combo.accelerator().expect("非 none 档应换算出键位描述");
            let shortcut =
                Shortcut::from_str(text).unwrap_or_else(|e| panic!("{text} 应能解析：{e}"));
            ids.push(shortcut.id());
        }
        let unique = ids.iter().collect::<std::collections::HashSet<_>>();
        assert_eq!(unique.len(), ids.len(), "各档键位应互不相同");
        assert_eq!(HotkeyCombo::None.accelerator(), None, "none 不换算键位");
    }

    // ---------------- 第 1 波四项：类型开关 / 项目屏蔽 / 知道了范围 / 压制行为 ----------------

    /// 五项新设置的默认值全部保持现状行为：类型开关都开、项目屏蔽空清单、
    /// 「知道了」一次清空全部、重要卡挂着时后到提醒静音压住。
    /// 旧版 settings.json 缺这些字段时同样各取默认。
    #[test]
    fn wave1_defaults_keep_current_behavior() {
        let settings = Settings::default();
        assert!(settings.notify_completed, "任务完成提醒默认开（现状）");
        assert!(settings.notify_notify, "普通通报提醒默认开（现状）");
        assert!(settings.muted_projects.is_empty(), "项目屏蔽默认空清单");
        assert_eq!(
            settings.ack_scope,
            AckScope::All,
            "知道了默认清空全部（现状）"
        );
        assert_eq!(
            settings.suppressed_alert,
            SuppressedAlertBehavior::KeepSilent,
            "重要卡挂着时后到提醒默认静音（现状）"
        );

        // 旧版设置文件缺这五个字段时各取默认。
        let settings: Settings =
            serde_json::from_str(r#"{ "position": "top_left", "sound": true }"#)
                .expect("旧版设置文件应能解析");
        assert!(settings.notify_completed);
        assert!(settings.notify_notify);
        assert!(settings.muted_projects.is_empty());
        assert_eq!(settings.ack_scope, AckScope::All);
        assert_eq!(
            settings.suppressed_alert,
            SuppressedAlertBehavior::KeepSilent
        );
    }

    /// 第 1 波五项设置存盘读回。
    #[test]
    fn wave1_settings_roundtrip() {
        let mut settings = Settings::default();
        settings.notify_completed = false;
        settings.notify_notify = false;
        settings.muted_projects = vec![r"E:\proj-a".into(), r"D:\proj-b".into()];
        settings.ack_scope = AckScope::Current;
        settings.suppressed_alert = SuppressedAlertBehavior::KeepSound;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert!(!parsed.notify_completed && !parsed.notify_notify);
        assert_eq!(parsed.muted_projects.len(), 2);
        assert_eq!(parsed.ack_scope, AckScope::Current);
        assert_eq!(parsed.suppressed_alert, SuppressedAlertBehavior::KeepSound);
        assert!(raw.contains("notify_completed") && raw.contains("muted_projects"));

        let mut settings = Settings::default();
        settings.suppressed_alert = SuppressedAlertBehavior::Replace;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.suppressed_alert, SuppressedAlertBehavior::Replace);
    }

    /// 目录写法归一化（第 1 波）：大小写、正反斜杠、尾斜杠、连续斜杠、首尾
    /// 空白都统一；非 ASCII（中文路径）不受小写化影响；空串与纯斜杠归一为空串。
    #[test]
    fn normalize_dir_path_unifies_case_slashes_and_trailing() {
        assert_eq!(
            normalize_dir_path(r#"E:\Proj-A\"#),
            normalize_dir_path("e:/proj-a")
        );
        assert_eq!(
            normalize_dir_path(r#"  E:\\proj\\a\\  "#),
            r"e:\proj\a",
            "合并连续斜杠、去首尾空白"
        );
        assert_eq!(
            normalize_dir_path(r"E:\项目\目录"),
            r"e:\项目\目录",
            "中文路径原样保留"
        );
        assert_eq!(normalize_dir_path(""), "");
        assert_eq!(normalize_dir_path(r"\\"), "", "纯斜杠归一为空串");
        assert_eq!(
            normalize_dir_path(r"D:\TEST\Dir/"),
            normalize_dir_path(r"d:\test\dir"),
            "正反斜杠混合也算同一个目录"
        );
    }

    /// 项目屏蔽命中判定（第 1 波）：清单里任意写法都能命中同一目录的不同写法；
    /// 清单为空、目录为空（配额告警这类无目录的内部提醒）都不命中。
    #[test]
    fn project_dir_muted_matches_normalized_paths() {
        let muted = vec![r#"E:\Proj-A\"#.to_string()];
        assert!(project_dir_muted(&muted, r"e:/proj-a"));
        assert!(project_dir_muted(&muted, r"E:\proj-a"));
        assert!(
            !project_dir_muted(&muted, r"E:\proj-a\sub"),
            "按目录精确匹配，子目录不在屏蔽范围"
        );
        assert!(!project_dir_muted(&muted, r"E:\proj-b"), "其他项目不命中");
        assert!(!project_dir_muted(&muted, ""), "没有目录的提醒不命中");
        assert!(!project_dir_muted(&[], r"E:\proj-a"), "空清单不命中");
    }

    /// 项目清单合并（第 1 波）：屏蔽清单存盘前已归一化成规范写法（如 e:\proja），
    /// 与历史留底里的原样写法（如 E:\ProjA）精确比较对不上——合并必须按
    /// 归一化去重，同一目录只出一行、展示沿用首次出现的写法；清单里多出的
    /// 目录补在后面；空串与纯斜杠条目不进结果。
    #[test]
    fn merge_project_dirs_dedups_by_normalized_path() {
        // 历史原样写法 + 清单里的规范写法：同一目录只保留一行（原样写法）。
        let merged = merge_project_dirs(
            vec![r"E:\ProjA".to_string(), r"D:\proj-b".to_string()],
            vec![r"e:\proja".to_string()],
        );
        assert_eq!(
            merged,
            vec![r"E:\ProjA".to_string(), r"D:\proj-b".to_string()],
            "清单里的规范写法与历史重复时不再追加"
        );

        // 屏蔽了历史中已不见的目录：按清单写法补在后面，随时恢复。
        let merged = merge_project_dirs(
            vec![r"E:\ProjA".to_string()],
            vec![r"d:\gone-project".to_string()],
        );
        assert_eq!(
            merged,
            vec![r"E:\ProjA".to_string(), r"d:\gone-project".to_string()]
        );

        // 大小写与斜杠方向不同的写法也算同一个目录。
        let merged = merge_project_dirs(
            vec![r"E:\ProjA\".to_string()],
            vec![r#"e:/proja/"#.to_string()],
        );
        assert_eq!(
            merged,
            vec![r"E:\ProjA\".to_string()],
            "不同写法同一目录只出一行"
        );

        // 清单里的空串与纯斜杠条目不进结果。
        let merged = merge_project_dirs(vec![], vec![String::new(), r#"\\"#.to_string()]);
        assert!(merged.is_empty(), "空串与纯斜杠不产生列表行");
    }

    /// 手改设置文件写进不认识的第 1 波档位时与其他封闭选项同一路数：
    /// 整份设置解析失败，由 load() 回到默认值兜底。
    #[test]
    fn unknown_wave1_values_fall_back_to_defaults() {
        let raw = r#"{
            "position": "top_left",
            "ack_scope": "only_this_row",
            "suppressed_alert": "flash_all"
        }"#;
        assert!(
            serde_json::from_str::<Settings>(raw).is_err(),
            "不认识的档位值应导致整份设置解析失败"
        );
        assert_eq!(Settings::default().ack_scope, AckScope::All);
        assert_eq!(
            Settings::default().suppressed_alert,
            SuppressedAlertBehavior::KeepSilent
        );
    }

    // ---------------- 第 2 波两项：播报内容格式 / 播报方式 ----------------

    /// 两项新设置的默认值全部保持现状行为：格式取「标准」（现状拼装）、
    /// 方式取「依次念完」（现状排队）。旧版 settings.json 缺字段时同样各取默认。
    #[test]
    fn wave2_voice_defaults_keep_current_behavior() {
        let settings = Settings::default();
        assert_eq!(
            settings.voice_speech_format,
            VoiceSpeechFormat::Standard,
            "播报格式默认「标准：含对话标题」（现状）"
        );
        assert_eq!(
            settings.voice_queue_mode,
            VoiceQueueMode::Sequential,
            "播报方式默认「依次念完」（现状）"
        );

        // 旧版设置文件缺这两个字段时各取默认。
        let settings: Settings =
            serde_json::from_str(r#"{ "position": "top_left", "sound": true, "voice": true }"#)
                .expect("旧版设置文件应能解析");
        assert_eq!(settings.voice_speech_format, VoiceSpeechFormat::Standard);
        assert_eq!(settings.voice_queue_mode, VoiceQueueMode::Sequential);
    }

    /// 两项新设置存盘读回。
    #[test]
    fn wave2_voice_settings_roundtrip() {
        let mut settings = Settings::default();
        settings.voice_speech_format = VoiceSpeechFormat::WithProject;
        settings.voice_queue_mode = VoiceQueueMode::InterruptLatest;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.voice_speech_format, VoiceSpeechFormat::WithProject);
        assert_eq!(parsed.voice_queue_mode, VoiceQueueMode::InterruptLatest);
        assert!(
            raw.contains("voice_speech_format") && raw.contains("voice_queue_mode"),
            "字段名应原样写进设置文件"
        );

        let mut settings = Settings::default();
        settings.voice_speech_format = VoiceSpeechFormat::Minimal;
        settings.voice_queue_mode = VoiceQueueMode::Sequential;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.voice_speech_format, VoiceSpeechFormat::Minimal);
        assert_eq!(parsed.voice_queue_mode, VoiceQueueMode::Sequential);
    }

    /// 手改设置文件写进不认识的第 2 波档位时与其他封闭选项同一路数：
    /// 整份设置解析失败，由 load() 回到默认值兜底。
    #[test]
    fn unknown_wave2_voice_values_fall_back_to_defaults() {
        let raw = r#"{
            "position": "top_left",
            "voice_speech_format": "with_title_only",
            "voice_queue_mode": "only_latest_no_interrupt"
        }"#;
        assert!(
            serde_json::from_str::<Settings>(raw).is_err(),
            "不认识的档位值应导致整份设置解析失败"
        );
        assert_eq!(
            Settings::default().voice_speech_format,
            VoiceSpeechFormat::Standard
        );
        assert_eq!(
            Settings::default().voice_queue_mode,
            VoiceQueueMode::Sequential
        );
    }

    // ---------------- 第 3 波两项：防窥模式 / 弹窗密度 ----------------

    /// 两项新设置的默认值全部保持现状行为：防窥模式关（卡片完整显示正文与
    /// 项目名）、弹窗密度取「标准」（改动前写死的尺寸档）。旧版 settings.json
    /// 缺这两个字段时同样各取默认。
    #[test]
    fn wave3_privacy_and_density_defaults_keep_current_behavior() {
        let settings = Settings::default();
        assert!(
            !settings.privacy_hide_details,
            "防窥模式默认关（现状完整显示）"
        );
        assert_eq!(
            settings.card_density,
            CardDensity::Standard,
            "弹窗密度默认标准档（现状尺寸）"
        );

        let settings: Settings =
            serde_json::from_str(r#"{ "position": "top_left", "sound": true, "voice": true }"#)
                .expect("旧版设置文件应能解析");
        assert!(!settings.privacy_hide_details);
        assert_eq!(settings.card_density, CardDensity::Standard);
    }

    /// 两项新设置存盘读回。
    #[test]
    fn wave3_privacy_and_density_roundtrip() {
        let mut settings = Settings::default();
        settings.privacy_hide_details = true;
        settings.card_density = CardDensity::Compact;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert!(parsed.privacy_hide_details);
        assert_eq!(parsed.card_density, CardDensity::Compact);
        assert!(
            raw.contains("privacy_hide_details") && raw.contains("card_density"),
            "字段名应原样写进设置文件"
        );

        let mut settings = Settings::default();
        settings.card_density = CardDensity::Large;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.card_density, CardDensity::Large);
        assert!(!parsed.privacy_hide_details);
    }

    /// 手改设置文件写进不认识的密度档位时与其他封闭选项同一路数：
    /// 整份设置解析失败，由 load() 回到默认值兜底（标准档）。
    #[test]
    fn unknown_wave3_density_value_falls_back_to_defaults() {
        let raw = r#"{ "position": "top_left", "card_density": "huge" }"#;
        assert!(
            serde_json::from_str::<Settings>(raw).is_err(),
            "不认识的档位值应导致整份设置解析失败"
        );
        assert_eq!(Settings::default().card_density, CardDensity::Standard);
    }

    /// 密度档的窗口尺寸表（第 3 波）：标准档与改动前写死的尺寸逐项一致
    /// （卡片 380×178、轻量条 380×44、高度上限 460）；紧凑档整体收窄省桌面；
    /// 大字档整体放宽，宽与高度上限必须大于标准档，防止放大后的文字被裁。
    #[test]
    fn card_density_sizes_keep_standard_identical_to_current() {
        assert_eq!(CardDensity::Standard.card_size(), (380.0, 178.0));
        assert_eq!(CardDensity::Standard.bar_size(), (380.0, 44.0));
        assert_eq!(CardDensity::Standard.card_max_height(), 460.0);

        let (cw, ch) = CardDensity::Compact.card_size();
        assert_eq!((cw, ch), (320.0, 140.0));
        assert!(cw < 380.0 && ch < 178.0, "紧凑档卡片要更窄更矮");
        assert_eq!(CardDensity::Compact.bar_size(), (320.0, 38.0));
        assert!(
            CardDensity::Compact.card_max_height() < 460.0,
            "紧凑档高度上限收窄"
        );

        let (lw, lh) = CardDensity::Large.card_size();
        assert_eq!((lw, lh), (460.0, 220.0));
        assert!(lw > 380.0 && lh > 178.0, "大字档卡片要更宽更高");
        assert_eq!(CardDensity::Large.bar_size(), (460.0, 50.0));
        assert!(
            CardDensity::Large.card_max_height() > 460.0,
            "大字档高度上限放宽，防止文字被裁"
        );

        // 档位名与页面 data-density 一一对应，不认识的值不会出现。
        assert_eq!(CardDensity::Compact.page_name(), "compact");
        assert_eq!(CardDensity::Standard.page_name(), "standard");
        assert_eq!(CardDensity::Large.page_name(), "large");
    }

    // ---------------- 第 4 波三项：托盘左键动作 / 恢复默认 / 清空历史 ----------------

    /// 托盘左键动作（第 4 波 tray-left-click-action）：默认「智能切换」＝改动前
    /// 写死的规则，行为不变；旧版 settings.json 缺字段时同样取默认；
    /// 各档存盘读回字段名原样落盘。
    #[test]
    fn wave4_tray_click_defaults_keep_current_behavior() {
        assert_eq!(
            Settings::default().tray_click_action,
            TrayClickAction::Smart,
            "托盘左键默认智能切换（现状行为）"
        );

        let settings: Settings =
            serde_json::from_str(r#"{ "position": "top_left", "sound": true, "voice": true }"#)
                .expect("旧版设置文件应能解析");
        assert_eq!(settings.tray_click_action, TrayClickAction::Smart);

        let mut settings = Settings::default();
        settings.tray_click_action = TrayClickAction::TogglePause;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.tray_click_action, TrayClickAction::TogglePause);
        assert!(
            raw.contains("tray_click_action"),
            "字段名应原样写进设置文件"
        );
    }

    /// 手改设置文件写进不认识的托盘动作档位时与其他封闭选项同一路数：
    /// 整份设置解析失败，由 load() 回到默认值兜底（智能切换）。
    #[test]
    fn unknown_wave4_tray_click_value_falls_back_to_defaults() {
        let raw = r#"{ "position": "top_left", "tray_click_action": "quit_app" }"#;
        assert!(
            serde_json::from_str::<Settings>(raw).is_err(),
            "不认识的档位值应导致整份设置解析失败"
        );
        assert_eq!(
            Settings::default().tray_click_action,
            TrayClickAction::Smart
        );
    }

    /// 恢复默认设置（第 4 波 settings-reset-defaults）：改乱一批会即时生效的
    /// 配置后走 apply_settings（与保存同一套生效流程），state 里的设置应逐项
    /// 回到出厂默认。autostart 保持与默认一致，不在这份检查里碰注册表。
    #[test]
    fn reset_defaults_restores_factory_settings_through_apply() {
        let dir =
            std::env::temp_dir().join(format!("agentbell-reset-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (audio_tx, _audio_rx) = std::sync::mpsc::channel();
        let state = AppState::new(audio_tx);
        // 历史留底指进临时目录：万一有清理动作也不碰真实历史。
        *state.history_file.lock().unwrap() = dir.join("reminders.jsonl");

        // 把一批「保存时立即生效联动」的配置改乱（含第 1 波以来的屏蔽清单）。
        {
            let mut s = state.settings.lock().unwrap();
            s.position = Position::TopLeft;
            s.card_density = CardDensity::Large;
            s.ui_theme = UiTheme::Light;
            s.indicator_edge_glow = true;
            s.indicator_capsule = true;
            s.capsule_position = CapsulePosition::TopLeft;
            s.hotkey_open_list = HotkeyBinding {
                enabled: true,
                combo: HotkeyCombo::CtrlAltB,
            };
            s.muted_projects = vec![r"E:\proj".into()];
            s.muted_agents = vec!["zcode".into()];
            s.agent_sound_files
                .insert("zcode".into(), r"C:\sounds\z.wav".into());
            s.tray_click_action = TrayClickAction::History;
            s.privacy_hide_details = true;
            s.dnd_enabled = true;
            s.realert = false;
        }

        let previous = state.settings.lock().unwrap().clone();
        let defaults = Settings::default();
        apply_settings(&state, &previous, defaults.clone()).unwrap();

        let after = state.settings.lock().unwrap();
        // 即时生效联动的各项全部归位：位置、密度、主题、常驻指示、胶囊角落、
        // 快捷键（默认不启用、不绑定）。
        assert_eq!(after.position, Position::BottomRight);
        assert_eq!(after.card_density, CardDensity::Standard);
        assert_eq!(after.ui_theme, UiTheme::FollowSystem);
        assert!(!after.indicator_edge_glow && !after.indicator_capsule);
        assert!(after.indicator_tray_badge, "托盘角标恢复默认开");
        assert_eq!(after.capsule_position, CapsulePosition::BottomRight);
        assert!(!after.hotkey_open_list.enabled);
        assert_eq!(after.hotkey_open_list.combo, HotkeyCombo::None);
        // 屏蔽清单与专属音登记一并清空（恢复出厂的语义）。
        assert!(after.muted_projects.is_empty());
        assert!(after.muted_agents.is_empty());
        assert!(after.agent_sound_files.is_empty());
        // 其余代表性配置同样回默认：托盘左键智能切换、防窥关、免打扰关、重呼开。
        assert_eq!(after.tray_click_action, TrayClickAction::Smart);
        assert!(!after.privacy_hide_details);
        assert!(!after.dnd_enabled);
        assert!(after.realert);
        drop(after);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 接入过的助手清单合并（第 4 波 connected_agents 抽出的纯逻辑）：
    /// 「清空历史记录」清掉留底后，设置里留存的屏蔽助手与专属音登记仍要在列；
    /// 历史与存量合并去重、按已知名单顺序排；杂散标识即使混进设置也不出现。
    #[test]
    fn connected_agent_ids_merge_history_with_settings_leftovers() {
        // 清空历史后：留底扫描为空，设置存量照常列出（能取消屏蔽/摘专属音）。
        let merged = merge_known_agents(vec![], vec!["zcode".into(), "codex".into()]);
        assert_eq!(merged, vec!["zcode".to_string(), "codex".to_string()]);

        // 历史与存量合并去重，按已知名单顺序排（zcode 在 workbuddy 之前）。
        let merged = merge_known_agents(
            vec!["workbuddy".into()],
            vec!["zcode".into(), "workbuddy".into()],
        );
        assert_eq!(merged, vec!["zcode".to_string(), "workbuddy".to_string()]);

        // 双方都没有：空清单，设置页助手块不出现。
        assert!(merge_known_agents(vec![], vec![]).is_empty());

        // 杂散标识（不在已知名单，如 MCP 自报的）即使进了旧配置也不出现。
        assert!(merge_known_agents(vec![], vec!["mybot".into()]).is_empty());
    }

    // ---------------- 第 5 波四项：停顿间隔 / 重呼补念 / 音色档 / 快捷静音时长 ----------------

    /// 四项新设置的默认值全部保持现状行为：不停顿、仅重放提示音、按轻重
    /// 区分、静音 30 分钟。旧版 settings.json 缺字段时同样各取默认。
    #[test]
    fn wave5_sound_defaults_keep_current_behavior() {
        let settings = Settings::default();
        assert_eq!(
            settings.sound_voice_gap,
            SoundVoiceGap::None,
            "停顿间隔默认不停顿（现状）"
        );
        assert_eq!(
            settings.realert_voice,
            RealertVoice::SoundOnly,
            "重呼默认仅重放提示音（现状）"
        );
        assert_eq!(
            settings.beep_tone,
            BeepTone::ByLevel,
            "音色默认按轻重区分（现状）"
        );
        assert_eq!(settings.quick_mute_mins, 30, "快捷静音默认 30 分钟（现状）");

        // 旧版设置文件缺这四个字段时各取默认。
        let settings: Settings =
            serde_json::from_str(r#"{ "position": "top_left", "sound": true, "voice": true }"#)
                .expect("旧版设置文件应能解析");
        assert_eq!(settings.sound_voice_gap, SoundVoiceGap::None);
        assert_eq!(settings.realert_voice, RealertVoice::SoundOnly);
        assert_eq!(settings.beep_tone, BeepTone::ByLevel);
        assert_eq!(settings.quick_mute_mins, 30);
    }

    /// 四项新设置存盘读回，字段名原样写进设置文件。
    #[test]
    fn wave5_sound_settings_roundtrip() {
        let mut settings = Settings::default();
        settings.sound_voice_gap = SoundVoiceGap::OneSecond;
        settings.realert_voice = RealertVoice::EveryRound;
        settings.beep_tone = BeepTone::AllSoft;
        settings.quick_mute_mins = 120;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.sound_voice_gap, SoundVoiceGap::OneSecond);
        assert_eq!(parsed.realert_voice, RealertVoice::EveryRound);
        assert_eq!(parsed.beep_tone, BeepTone::AllSoft);
        assert_eq!(parsed.quick_mute_mins, 120);
        assert!(
            raw.contains("sound_voice_gap")
                && raw.contains("realert_voice")
                && raw.contains("beep_tone")
                && raw.contains("quick_mute_mins"),
            "字段名应原样写进设置文件"
        );

        let mut settings = Settings::default();
        settings.sound_voice_gap = SoundVoiceGap::HalfSecond;
        settings.realert_voice = RealertVoice::OnEscalation;
        settings.beep_tone = BeepTone::AllCrisp;
        settings.quick_mute_mins = 15;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.sound_voice_gap, SoundVoiceGap::HalfSecond);
        assert_eq!(parsed.realert_voice, RealertVoice::OnEscalation);
        assert_eq!(parsed.beep_tone, BeepTone::AllCrisp);
        assert_eq!(parsed.quick_mute_mins, 15);
    }

    /// 停顿间隔各档的时长换算：默认档必须是零时长（与改动前逐字一致）。
    #[test]
    fn sound_voice_gap_durations_match_options() {
        assert_eq!(SoundVoiceGap::None.duration(), Duration::ZERO, "默认不停顿");
        assert_eq!(
            SoundVoiceGap::HalfSecond.duration(),
            Duration::from_millis(500)
        );
        assert_eq!(SoundVoiceGap::OneSecond.duration(), Duration::from_secs(1));
        assert_eq!(
            SoundVoiceGap::OneAndHalfSeconds.duration(),
            Duration::from_millis(1500)
        );
    }

    /// 快捷静音时长只认 15/30/60/120 分钟；旁路送来的界外值回到默认 30 分钟
    /// （与原有写死的时长一致）。
    #[test]
    fn quick_mute_mins_accepts_only_known_steps() {
        for mins in [15, 30, 60, 120] {
            assert_eq!(clamp_quick_mute_mins(mins), mins);
        }
        assert_eq!(clamp_quick_mute_mins(0), 30, "界外的值回到默认 30 分钟");
        assert_eq!(clamp_quick_mute_mins(45), 30);
        assert_eq!(clamp_quick_mute_mins(240), 30);
    }

    /// 手改设置文件写进不认识的第 5 波档位时与其他封闭选项同一路数：
    /// 整份设置解析失败，由 load() 回到默认值兜底。
    #[test]
    fn unknown_wave5_values_fall_back_to_defaults() {
        let raw = r#"{
            "position": "top_left",
            "sound_voice_gap": "secs_3",
            "realert_voice": "only_once",
            "beep_tone": "all_loud"
        }"#;
        assert!(
            serde_json::from_str::<Settings>(raw).is_err(),
            "不认识的档位值应导致整份设置解析失败"
        );
        assert_eq!(Settings::default().sound_voice_gap, SoundVoiceGap::None);
        assert_eq!(Settings::default().realert_voice, RealertVoice::SoundOnly);
        assert_eq!(Settings::default().beep_tone, BeepTone::ByLevel);
    }

    // ---------------- 第 6 波两项：关键词屏蔽 / 配额重置恢复提醒 ----------------

    /// 两项新设置的默认值全部保持现状行为：关键词屏蔽空清单（不按词屏蔽）、
    /// 配额重置恢复提醒关（到点仅静默重新武装）。旧版 settings.json 缺字段时
    /// 同样各取默认；存盘读回字段名原样落盘。
    #[test]
    fn wave6_defaults_and_roundtrip() {
        let settings = Settings::default();
        assert!(
            settings.muted_keywords.is_empty(),
            "关键词屏蔽默认空清单（现状行为）"
        );
        assert!(
            !settings.usage_reset_notify,
            "配额重置恢复提醒默认关（现状行为）"
        );

        // 旧版设置文件缺这两个字段时各取默认。
        let settings: Settings =
            serde_json::from_str(r#"{ "position": "top_left", "sound": true, "voice": true }"#)
                .expect("旧版设置文件应能解析");
        assert!(settings.muted_keywords.is_empty());
        assert!(!settings.usage_reset_notify);

        // 存盘读回。
        let mut settings = Settings::default();
        settings.muted_keywords = vec!["巡检报告".into(), "deploy check".into()];
        settings.usage_reset_notify = true;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            parsed.muted_keywords,
            vec!["巡检报告".to_string(), "deploy check".to_string()]
        );
        assert!(parsed.usage_reset_notify);
        assert!(
            raw.contains("muted_keywords") && raw.contains("usage_reset_notify"),
            "字段名应原样写进设置文件"
        );
    }

    /// 屏蔽词清洗（第 6 波）：去首尾空白、剔空词、词条里夹的分隔符再拆、
    /// 按小写去重。纯逗号/换行输入清洗后必须是空清单——空串能匹配一切，
    /// 误填多余逗号绝不能把全部提醒都屏蔽掉。
    #[test]
    fn sanitize_muted_keywords_trims_splits_and_drops_empty() {
        // 常规清洗：首尾空白、空词、大小写重复都处理。
        assert_eq!(
            sanitize_muted_keywords(vec![
                "  巡检报告  ".into(),
                "巡检报告".into(),
                "".into(),
                "   ".into()
            ]),
            vec!["巡检报告".to_string()],
            "去空白、去重、剔空词"
        );
        assert_eq!(
            sanitize_muted_keywords(vec!["Deploy Check".into(), "deploy check".into()]),
            vec!["Deploy Check".to_string()],
            "大小写不同的重复词只留首个原始写法"
        );
        // 词条里还夹着分隔符：界面已拆好，这里兜住手改配置文件的整串写法。
        assert_eq!(
            sanitize_muted_keywords(vec!["巡检, deploy check\n每日报告".into()]),
            vec![
                "巡检".to_string(),
                "deploy check".to_string(),
                "每日报告".to_string()
            ],
            "词条里的逗号与换行再拆一次"
        );
        assert_eq!(
            sanitize_muted_keywords(vec!["a，b".into()]),
            vec!["a".to_string(), "b".to_string()],
            "中文逗号同样当分隔符"
        );
        // 关键边界：纯分隔符输入得到空清单——绝不留下空词去匹配空字符串。
        assert_eq!(
            sanitize_muted_keywords(vec![",".into(), "，\n".into()]),
            Vec::<String>::new()
        );
        assert!(sanitize_muted_keywords(vec![]).is_empty());
    }

    /// 屏蔽词命中判定（第 6 波）：不区分大小写地匹配标题与说明，命中返回
    /// 该词；清单为空、空词条目都不命中（不会因误填空词屏蔽一切）。
    #[test]
    fn muted_keyword_hit_matches_case_insensitive_in_title_or_message() {
        let words = vec!["巡检报告".to_string(), "deploy check".to_string()];
        // 标题命中（大小写不同也算）。
        assert_eq!(
            muted_keyword_hit(&words, "例行 DEPLOY CHECK 完成", "一切正常"),
            Some("deploy check".to_string())
        );
        // 说明命中。
        assert_eq!(
            muted_keyword_hit(&words, "任务完成", "本条来自定时巡检报告任务"),
            Some("巡检报告".to_string())
        );
        // 都不命中。
        assert_eq!(muted_keyword_hit(&words, "任务完成", "构建通过"), None);
        // 清单为空：什么都不命中。
        assert_eq!(muted_keyword_hit(&[], "巡检报告", "deploy check"), None);
        // 空词条目（防御）：不命中，绝不把空串当词匹配一切。
        let with_blank = vec![String::new(), "   ".to_string()];
        assert_eq!(muted_keyword_hit(&with_blank, "任意标题", "任意说明"), None);
    }

    // ---------------- 第 7 波三项：终端匹配规则 / 优先切终端 / 减弱动画 ----------------

    /// 四项新设置的默认值全部保持现状行为：严格匹配关（宽松匹配＝现状）、
    /// 补充程序名空（只有内置名单＝现状）、优先切终端清单空（全部自动＝
    /// 桌面端直达＝现状）、减弱动画关（保留全部动画＝现状）。旧版
    /// settings.json 缺这些字段时同样各取默认；存盘读回字段名原样落盘。
    #[test]
    fn wave7_defaults_keep_current_behavior() {
        let settings = Settings::default();
        assert!(
            !settings.terminal_strict_match,
            "严格匹配默认关（宽松匹配＝现状）"
        );
        assert!(
            settings.terminal_extra_exes.is_empty(),
            "补充程序名默认空（只有内置名单＝现状）"
        );
        assert!(
            settings.terminal_first_agents.is_empty(),
            "优先切终端默认空（全部自动＝桌面端直达＝现状）"
        );
        assert!(
            !settings.reduce_motion,
            "减弱动画默认关（保留全部动画＝现状）"
        );

        // 旧版 settings.json 缺这四个字段时各取默认。
        let settings: Settings =
            serde_json::from_str(r#"{ "position": "top_left", "sound": true, "voice": true }"#)
                .expect("旧版设置文件应能解析");
        assert!(!settings.terminal_strict_match);
        assert!(settings.terminal_extra_exes.is_empty());
        assert!(settings.terminal_first_agents.is_empty());
        assert!(!settings.reduce_motion);

        // 存盘读回：开关原样、清单字段名原样写进设置文件。
        let mut settings = Settings::default();
        settings.terminal_strict_match = true;
        settings.terminal_extra_exes = vec!["idea64.exe".into(), "Warp".into()];
        settings.terminal_first_agents = vec!["codex".into()];
        settings.reduce_motion = true;
        let raw = serde_json::to_string(&settings).unwrap();
        let parsed: Settings = serde_json::from_str(&raw).unwrap();
        assert!(parsed.terminal_strict_match);
        // serde 往返原样保存；转小写、补 .exe 后缀等清洗发生在保存生效
        // （apply_settings）时，由 sanitize_exe_names 的专项检查覆盖。
        assert_eq!(
            parsed.terminal_extra_exes,
            vec!["idea64.exe".to_string(), "Warp".to_string()]
        );
        assert_eq!(parsed.terminal_first_agents, vec!["codex".to_string()]);
        assert!(parsed.reduce_motion);
        assert!(
            raw.contains("terminal_strict_match")
                && raw.contains("terminal_extra_exes")
                && raw.contains("terminal_first_agents")
                && raw.contains("reduce_motion"),
            "字段名应原样写进设置文件"
        );
    }

    /// 补充程序名清洗（第 7 波）：去空白、转小写、补 .exe 后缀、再拆分隔符、
    /// 剔空条目、按小写去重。纯分隔符输入得到空清单——空串做后缀匹配会把
    /// 一切进程都认成终端。
    #[test]
    fn sanitize_exe_names_trims_lowercases_and_appends_exe() {
        assert_eq!(
            sanitize_exe_names(vec![
                "  Idea64.exe  ".into(),
                "warp".into(),
                "WARP.EXE".into()
            ]),
            vec!["idea64.exe".to_string(), "warp.exe".to_string()],
            "转小写、补后缀、去重"
        );
        // 词条里夹着分隔符：界面已拆好，这里兜住手改配置文件的整串写法。
        assert_eq!(
            sanitize_exe_names(vec!["sublime_text, nova; 某终端\nkitty".into()]),
            vec![
                "sublime_text.exe".to_string(),
                "nova.exe".to_string(),
                "某终端.exe".to_string(),
                "kitty.exe".to_string()
            ],
            "逗号/分号/换行都当分隔符，中文条目不损坏"
        );
        assert_eq!(
            sanitize_exe_names(vec!["  ".into(), "".into(), "，;".into()]),
            Vec::<String>::new(),
            "空条目剔除，绝不留下空串做后缀匹配"
        );
        assert!(sanitize_exe_names(vec![]).is_empty());
    }

    /// 优先切回终端的助手清单清洗（第 7 波）：去空白、转小写、剔空、去重。
    #[test]
    fn sanitize_agent_ids_trims_lowercases_and_dedups() {
        assert_eq!(
            sanitize_agent_ids(vec!["  Codex  ".into(), "CODEX".into(), "mybot".into()]),
            vec!["codex".to_string(), "mybot".to_string()],
            "转小写、去重"
        );
        assert_eq!(
            sanitize_agent_ids(vec!["codex, trae\n".into()]),
            vec!["codex".to_string(), "trae".to_string()],
            "逗号与换行再拆一次"
        );
        assert_eq!(
            sanitize_agent_ids(vec!["  ".into(), "，".into()]),
            Vec::<String>::new(),
            "空条目剔除"
        );
    }

    #[test]
    fn sanitize_normalizes_muted_agents_and_drops_invalid_sound_paths() {
        let mut s = Settings::default();
        s.muted_agents = vec![" Codex ".into(), "zcode, CODEX".into(), "  ".into()];
        s.agent_sound_files
            .insert("  ".into(), r"C:\outside\fake.wav".into());
        s.agent_sound_files
            .insert(" Codex ".into(), r"C:\outside\fake.wav".into());
        s.sanitize();
        assert_eq!(
            s.muted_agents,
            vec!["codex".to_string(), "zcode".to_string()]
        );
        assert!(s.agent_sound_files.is_empty());
    }

    // ---------------- 第 8 波：设置导出与导入 ----------------

    /// 导入校验（纯逻辑）：完整设置能解析回来；JSON 写坏、字段值改乱、
    /// 根本不是 AgentBell 的设置都要明确报错——导入绝不静默退回默认
    /// （与启动读取的兜底路数刻意不同）。报错按传入语言（简中断言原句）。
    #[test]
    fn parse_imported_accepts_valid_and_rejects_broken() {
        use agentbell_core::i18n::Lang;
        let lang = Lang::ZhCn;
        // 与导出同构的完整设置：能原样解析回来。
        let mut settings = Settings::default();
        settings.sound = false;
        settings.voice_volume = 55;
        settings.muted_agents = vec!["codex".into()];
        let raw = serde_json::to_string_pretty(&settings).unwrap();
        let parsed = parse_imported(&raw, lang).expect("导出的设置应能通过导入校验");
        assert!(!parsed.sound);
        assert_eq!(parsed.voice_volume, 55);
        assert_eq!(parsed.muted_agents, vec!["codex".to_string()]);

        // 手改档位值改乱的文件：明确报错，信息里说清是设置内容的问题。
        let err = parse_imported(r#"{ "position": "bogus_spot" }"#, lang).unwrap_err();
        assert!(err.contains("设置"), "报错应指向内容不是设置：{err}");
        assert!(!err.contains("JSON"), "语法没坏就不该报成 JSON 问题：{err}");

        // JSON 本身写坏：报错信息指向 JSON 问题。
        let err = parse_imported("{ not json", lang).unwrap_err();
        assert!(err.contains("JSON"), "语法错应报 JSON 问题：{err}");

        // 根本不是对象（如一份纯文本）：同样明确报错。
        assert!(parse_imported("just a note", lang).is_err());
    }

    /// 选错文件的拦截（复核发现的漏洞）：设置声明允许缺字段取默认、多余
    /// 字段被忽略，光靠解析本身拦不住——「全是别的软件的配置项」与「空
    /// 对象」都能解析成全默认设置，导入等于把几十项习惯配置无声重置成
    /// 出厂默认还报成功。两者都必须被明确拒绝。夹着至少一个设置字段的
    /// 文件（手写文件带备注字段之类）照常放行。
    #[test]
    fn parse_imported_rejects_empty_and_unknown_only_objects() {
        use agentbell_core::i18n::Lang;
        let lang = Lang::ZhCn;
        // 全是认不出的字段：别的软件的 JSON 配置文件长这样。
        let err = parse_imported(r#"{ "foo": 1, "bar": "baz" }"#, lang).unwrap_err();
        assert!(
            err.contains("不是 AgentBell 的设置"),
            "选错文件应明确报错：{err}"
        );
        // 空对象：同样会解析成全默认，必须拦下。
        let err = parse_imported("{}", lang).unwrap_err();
        assert!(
            err.contains("不是 AgentBell 的设置"),
            "空对象应明确报错：{err}"
        );
        // 数组、数字、null 这类非对象 JSON 同样拒绝。
        assert!(parse_imported("[1,2,3]", lang).is_err());
        assert!(parse_imported("42", lang).is_err());
        assert!(parse_imported("null", lang).is_err());

        // 放行边界：认出至少一个设置字段就继续按声明校验（含未知备注字段
        // 不影响）；只写一个合法字段的半份文件也能通过并带出默认值。
        let parsed = parse_imported(r#"{ "sound": false, "note": "备注" }"#, lang)
            .expect("含已知字段的文件应放行");
        assert!(!parsed.sound);
        assert_eq!(parsed.voice_volume, 80, "缺失字段照常取默认");

        // 第 2 波：报错三语——英文档的报错也说清「不是 AgentBell 的设置」。
        let en_err = parse_imported("{}", Lang::En).unwrap_err();
        assert!(en_err.contains("AgentBell"), "{en_err}");
        let tw_err = parse_imported("{}", Lang::ZhTw).unwrap_err();
        assert!(tw_err.contains("設定"), "{tw_err}");
    }

    /// 已知字段清单的来源守住：清单从设置声明自身序列化得来，绝不能退化
    /// 成空集合（退化会让一切导入都被拒）；集合里要有跨分区、不同波次加
    /// 入的代表字段，防止实现被悄悄改成硬编码小名单。
    #[test]
    fn known_setting_keys_covers_declaration_and_stays_nonempty() {
        let keys = known_setting_keys();
        assert!(!keys.is_empty(), "清单不能为空");
        for field in [
            "position",
            "sound_file",
            "history_keep",
            "usage_alert",
            "terminal_extra_exes",
            "reduce_motion",
            "hotkey_open_list",
        ] {
            assert!(keys.contains(field), "清单应包含设置字段 {field}");
        }
    }

    /// 导入修正（纯逻辑）：开机自启永远保持本机现状；本机没有的朗读人声
    /// 退回系统默认、本机有或列表拿不到时保留；空人声标识一并回默认。
    #[test]
    fn prepare_imported_keeps_machine_autostart_and_voice() {
        let voices = vec!["voice-a".to_string(), "voice-b".to_string()];

        // 自启随本机：导入文件里是开，本机是关 → 保持关；反向同样。
        let mut imported = Settings::default();
        imported.voice_id = Some("voice-a".into());
        assert!(
            !prepare_imported(imported, false, &voices).autostart,
            "自启保持本机现状（关）"
        );
        let mut imported = Settings::default();
        imported.autostart = false;
        assert!(
            prepare_imported(imported, true, &voices).autostart,
            "自启保持本机现状（开）"
        );

        // 人声：本机列表里有 → 原样保留（含首尾空白也修剪后比对）。
        let imported = prepare_imported(
            Settings {
                voice_id: Some("voice-b".into()),
                ..Settings::default()
            },
            true,
            &voices,
        );
        assert_eq!(imported.voice_id, Some("voice-b".into()));

        // 人声：他机才有的标识 → 退回系统默认人声。
        let imported = prepare_imported(
            Settings {
                voice_id: Some("machine-other-voice".into()),
                ..Settings::default()
            },
            true,
            &voices,
        );
        assert!(imported.voice_id.is_none(), "本机没有的人声应回系统默认");

        // 空串人声（半配置状态）一并回默认。
        let imported = prepare_imported(
            Settings {
                voice_id: Some("   ".into()),
                ..Settings::default()
            },
            true,
            &voices,
        );
        assert!(imported.voice_id.is_none());

        // 本机人声列表拿不到（枚举失败、非 Windows）：不动原值，交给播放端退回。
        let imported = prepare_imported(
            Settings {
                voice_id: Some("voice-b".into()),
                ..Settings::default()
            },
            true,
            &[],
        );
        assert_eq!(
            imported.voice_id,
            Some("voice-b".into()),
            "列表拿不到时保留原值"
        );

        // 没配过人声的导入文件照常保持没有。
        let imported = prepare_imported(Settings::default(), true, &voices);
        assert!(imported.voice_id.is_none());
    }

    /// 导入含英文 / 繁中人声的设置文件不被误清（第 4 波自动检查）：人声校验
    /// 名单是本机认得的五语人声（简中/繁中/英文/日文/西文），只要标识在本机名单里就原样保留——包括
    /// 指向英文人声与繁中人声的标识；名单之外仍照常退回系统默认人声。
    #[test]
    fn prepare_imported_keeps_english_and_traditional_chinese_voices() {
        // 模拟的本机名单：简中 Huihui、繁中 Hanhan、英文 Zira 风格标识各一个。
        let voices = vec![
            "HKLM\\SOFTWARE\\Microsoft\\Speech\\Voices\\Tokens\\TTS_MS_ZH-CN_HUIHUI_11.0"
                .to_string(),
            "HKLM\\SOFTWARE\\Microsoft\\Speech\\Voices\\Tokens\\TTS_MS_ZH-TW_HANHAN_11.0"
                .to_string(),
            "HKLM\\SOFTWARE\\Microsoft\\Speech\\Voices\\Tokens\\TTS_MS_EN-US_ZIRA_11.0".to_string(),
        ];
        let keep = |voice_id: &str| {
            prepare_imported(
                Settings {
                    voice_id: Some(voice_id.into()),
                    ..Settings::default()
                },
                true,
                &voices,
            )
            .voice_id
        };
        // 简中 / 繁中 / 英文人声标识都原样保留。
        assert_eq!(
            keep("HKLM\\SOFTWARE\\Microsoft\\Speech\\Voices\\Tokens\\TTS_MS_ZH-CN_HUIHUI_11.0")
                .as_deref(),
            Some("HKLM\\SOFTWARE\\Microsoft\\Speech\\Voices\\Tokens\\TTS_MS_ZH-CN_HUIHUI_11.0"),
            "简中人声应保留"
        );
        assert_eq!(
            keep("HKLM\\SOFTWARE\\Microsoft\\Speech\\Voices\\Tokens\\TTS_MS_ZH-TW_HANHAN_11.0")
                .as_deref(),
            Some("HKLM\\SOFTWARE\\Microsoft\\Speech\\Voices\\Tokens\\TTS_MS_ZH-TW_HANHAN_11.0"),
            "繁中人声应保留（不得因「只认中文人声」被清）"
        );
        assert_eq!(
            keep("HKLM\\SOFTWARE\\Microsoft\\Speech\\Voices\\Tokens\\TTS_MS_EN-US_ZIRA_11.0")
                .as_deref(),
            Some("HKLM\\SOFTWARE\\Microsoft\\Speech\\Voices\\Tokens\\TTS_MS_EN-US_ZIRA_11.0"),
            "英文人声应保留"
        );
        // 名单之外的人声照常退回系统默认。
        assert!(
            keep("HKLM\\SOFTWARE\\Microsoft\\Speech\\Voices\\Tokens\\TTS_JA_JP_HARUKA_11.0")
                .is_none()
        );
    }

    #[test]
    fn scenario_presets_preserve_personal_fields_and_reject_unknown() {
        let mut base = Settings::default();
        base.ui_language = UiLanguage::En;
        base.autostart = false;
        base.position = Position::TopLeft;
        base.muted_agents = vec!["zcode".into()];
        base.sound_file = Some("custom.wav".into());
        base.privacy_hide_details = false;

        let balanced =
            apply_scenario_preset(&base, "balanced", agentbell_core::i18n::Lang::En).unwrap();
        assert!(balanced.sound && balanced.voice);
        assert_eq!(balanced.ui_language, UiLanguage::En);
        assert!(!balanced.autostart);
        assert_eq!(balanced.position, Position::TopLeft);
        assert_eq!(balanced.muted_agents, vec!["zcode".to_string()]);
        assert_eq!(balanced.sound_file.as_deref(), Some("custom.wav"));

        let focus = apply_scenario_preset(&base, "focus", agentbell_core::i18n::Lang::En).unwrap();
        assert!(!focus.sound && !focus.voice && focus.fullscreen_mute);
        assert_eq!(focus.normal_style, NormalStyle::Bar);

        let loud = apply_scenario_preset(&base, "loud", agentbell_core::i18n::Lang::En).unwrap();
        assert!(loud.sound && loud.voice && loud.notify_errors && loud.mask_enabled);
        assert_eq!(loud.voice_volume, 100);
        assert_eq!(loud.realert_pace, RealertPace::Persistent);

        let pres =
            apply_scenario_preset(&base, "presentation", agentbell_core::i18n::Lang::En).unwrap();
        assert!(!pres.sound && !pres.voice && pres.privacy_hide_details && pres.fullscreen_mute);

        assert!(apply_scenario_preset(&base, "invalid", agentbell_core::i18n::Lang::En).is_err());
    }

    fn prod_slice(src: &str) -> &str {
        let mut offset = 0usize;
        while let Some(rel) = src[offset..].find("mod tests") {
            let pos = offset + rel;
            let line_start = src[..pos].rfind('\n').map_or(0, |i| i + 1);
            if src[line_start..pos].trim().is_empty() {
                let mut attrs: Vec<&str> = src[..line_start].lines().rev().collect();
                let mut cut = line_start;
                let mut saw_cfg_test = false;
                for line in attrs.drain(..) {
                    let t = line.trim();
                    if t.is_empty() {
                        break;
                    }
                    if t.starts_with("#[") {
                        cut = cut.saturating_sub(line.len() + 1);
                        if t == "#[cfg(test)]" || t.starts_with("#[cfg(all(test,") {
                            saw_cfg_test = true;
                            break;
                        }
                    } else {
                        break;
                    }
                }
                if saw_cfg_test {
                    return &src[..cut.min(src.len())];
                }
            }
            offset = pos + "mod tests".len();
        }
        src
    }

    #[test]
    fn no_prod_mutex_lock_unwrap_in_gui() {
        let files: &[(&str, &str)] = &[
            ("state.rs", include_str!("state.rs")),
            ("win.rs", include_str!("win.rs")),
            ("settings.rs", include_str!("settings.rs")),
            ("mainui.rs", include_str!("mainui.rs")),
            ("indicators.rs", include_str!("indicators.rs")),
            ("quota.rs", include_str!("quota.rs")),
            ("pipe.rs", include_str!("pipe.rs")),
            ("main.rs", include_str!("main.rs")),
        ];

        for (name, src) in files {
            let prod: String = prod_slice(src)
                .lines()
                .map(|l| {
                    if l.trim_start().starts_with("//") {
                        ""
                    } else {
                        l
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            let mut pos = 0usize;
            while let Some(rel) = prod[pos..].find(".lock()") {
                let hit = pos + rel;
                let after = prod[hit + ".lock()".len()..].trim_start();
                assert!(
                    !after.starts_with(".unwrap()") && !after.starts_with(".expect("),
                    "{name} still has production .lock().unwrap()/expect() near byte {hit}"
                );
                pos = hit + ".lock()".len();
            }
        }
    }

    #[test]
    fn overlay_html_pages_have_five_language_i18n_parity() {
        use std::collections::{BTreeMap, BTreeSet};

        fn parse_js_i18n(page: &str, html: &str) -> BTreeMap<String, BTreeMap<String, String>> {
            let marker = "const I18N = {";
            let start = html
                .find(marker)
                .unwrap_or_else(|| panic!("{page}: missing {marker}"));
            let mut i = start + marker.len();
            let bytes = html.as_bytes();

            let skip_ws = |idx: &mut usize| {
                while *idx < bytes.len()
                    && (bytes[*idx].is_ascii_whitespace() || bytes[*idx] == b',')
                {
                    *idx += 1;
                }
            };
            let read_ident = |idx: &mut usize| -> String {
                let s = *idx;
                while *idx < bytes.len()
                    && (bytes[*idx].is_ascii_alphanumeric() || bytes[*idx] == b'_')
                {
                    *idx += 1;
                }
                html[s..*idx].to_string()
            };
            let read_js_string = |idx: &mut usize| -> String {
                assert_eq!(bytes[*idx], b'"', "{page}: expected '\"' at byte {}", *idx);
                *idx += 1;
                let mut out = String::new();
                while *idx < bytes.len() {
                    let ch = html[*idx..].chars().next().unwrap();
                    *idx += ch.len_utf8();
                    if ch == '\\' {
                        let esc = html[*idx..].chars().next().unwrap();
                        *idx += esc.len_utf8();
                        out.push(esc);
                    } else if ch == '"' {
                        return out;
                    } else {
                        out.push(ch);
                    }
                }
                panic!("{page}: unterminated string in I18N");
            };

            let mut langs = BTreeMap::new();
            loop {
                skip_ws(&mut i);
                if i < bytes.len() && bytes[i] == b'}' {
                    break;
                }
                let lang = read_ident(&mut i);
                assert!(!lang.is_empty(), "{page}: empty lang key in I18N");
                skip_ws(&mut i);
                assert_eq!(bytes[i], b':', "{page}: expected ':' after {lang}");
                i += 1;
                skip_ws(&mut i);
                assert_eq!(bytes[i], b'{', "{page}: expected '{{' for {lang}");
                i += 1;

                let mut entries = BTreeMap::new();
                loop {
                    skip_ws(&mut i);
                    if i < bytes.len() && bytes[i] == b'}' {
                        i += 1;
                        break;
                    }
                    let key = read_ident(&mut i);
                    assert!(!key.is_empty(), "{page}: empty entry key in {lang}");
                    skip_ws(&mut i);
                    assert_eq!(bytes[i], b':', "{page}: expected ':' after {lang}.{key}");
                    i += 1;
                    skip_ws(&mut i);
                    let val = read_js_string(&mut i);
                    assert!(
                        !val.trim().is_empty(),
                        "{page}: empty value for {lang}.{key}"
                    );
                    entries.insert(key, val);
                }
                langs.insert(lang, entries);
            }
            langs
        }

        let expected_langs: BTreeSet<&str> =
            ["zh_cn", "zh_tw", "en", "ja", "es"].into_iter().collect();
        let pages: &[(&str, &str)] = &[
            ("index.html", include_str!("../ui/index.html")),
            ("mask.html", include_str!("../ui/mask.html")),
            ("capsule.html", include_str!("../ui/capsule.html")),
        ];

        for (page, html) in pages {
            let parsed = parse_js_i18n(page, html);
            let actual_langs: BTreeSet<&str> = parsed.keys().map(String::as_str).collect();
            assert_eq!(
                actual_langs, expected_langs,
                "{page}: language set mismatch"
            );
            let base_keys: BTreeSet<&str> = parsed["zh_cn"].keys().map(String::as_str).collect();
            assert!(!base_keys.is_empty(), "{page}: zh_cn has no keys");
            for lang in &expected_langs {
                let keys: BTreeSet<&str> = parsed[*lang].keys().map(String::as_str).collect();
                assert_eq!(keys, base_keys, "{page}: key set mismatch in {lang}");
            }
        }
    }

    #[test]
    fn read_bounded_utf8_enforces_limit_and_validates_utf8() {
        let dir = std::env::temp_dir().join(format!(
            "agentbell-bounded-utf8-{}-{}",
            std::process::id(),
            chrono::Local::now()
                .timestamp_nanos_opt()
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let lang = agentbell_core::i18n::Lang::En;

        let ok_path = dir.join("ok.json");
        std::fs::write(&ok_path, "{\"ok\":1}").unwrap();
        assert_eq!(read_bounded_utf8(&ok_path, 8, lang).unwrap(), "{\"ok\":1}");
        assert!(read_bounded_utf8(&ok_path, 7, lang).is_err());

        let bad_utf8 = dir.join("bad.json");
        std::fs::write(&bad_utf8, [0xff, 0xfe, 0x7b, 0x7d]).unwrap();
        assert!(read_bounded_utf8(&bad_utf8, 64, lang).is_err());

        let missing = dir.join("missing.json");
        assert!(read_bounded_utf8(&missing, 64, lang).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_prod_raw_fs_write_in_gui() {
        let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for entry in std::fs::read_dir(&src_dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let prod = prod_slice(&text);
            for (idx, line) in prod.lines().enumerate() {
                let trimmed = line.trim();
                if trimmed.starts_with("//") {
                    continue;
                }
                assert!(
                    !trimmed.contains("fs::write("),
                    "{}:{} uses raw fs::write in production code (use agentbell_core::util::atomic_write)",
                    path.file_name().unwrap().to_string_lossy(),
                    idx + 1
                );
            }
        }
    }

    #[test]
    fn all_gui_tauri_commands_enforce_window_guard() {
        let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let checks: &[(&str, &str)] = &[
            ("settings.rs", "require_settings_window(&window)?"),
            ("mainui.rs", "require_settings_window(&window)?"),
            ("win.rs", "require_window_label(&window,"),
            ("indicators.rs", "require_window_label(&window,"),
        ];
        let mut total = 0usize;
        for (file, guard) in checks {
            let text = std::fs::read_to_string(src_dir.join(file)).unwrap();
            let prod = prod_slice(&text);
            let mut parts = prod.split("#[tauri::command]");
            let _ = parts.next();
            for (idx, block) in parts.enumerate() {
                let body = block.split("\n// ---").next().unwrap_or(block);
                assert!(
                    body.contains(guard),
                    "{file} command #{} is missing window guard `{guard}`",
                    idx + 1
                );
                total += 1;
            }
        }
        assert_eq!(
            total, 59,
            "expected all 59 GUI Tauri commands to be guarded"
        );
    }
}
