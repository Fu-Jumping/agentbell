//! 五语底层（界面语言档、系统语言映射纯函数与轻量静态五语词典：
//! 简体中文 / 地道繁体中文 / 自然英文 / 日语 / 西班牙语）。
//!
//! 设计取舍：
//! - 不引第三方翻译库：桌面端文案是有限集合，静态词典查表即得，无运行期开销；
//! - 词条以简体中文为基准语：磁盘留底与旧数据里存的中文原文，靠
//!   [`translate_event_label`] / [`translate_agent_name`] / [`translate_project`]
//!   等按当前语言现场翻译；真实项目目录名与助手发来的原文绝不机翻；
//! - 繁体中文按台湾常用界面用语翻译（設定／通知／確認／儲存／資料夾／檔案），
//!   不做简繁字符机械转换；日语与西班牙语均按当地桌面软件自然用语撰写。

use serde::{Deserialize, Serialize};

/// 界面实际生效的语言（五语）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lang {
    /// 简体中文（基准语，与改动前文案逐字一致）。
    ZhCn,
    /// 繁体中文（台湾常用界面用语）。
    ZhTw,
    /// 英文。
    En,
    /// 日语。
    Ja,
    /// 西班牙语。
    Es,
}

impl Lang {
    /// 传给网页窗口的语言代号（window.agentbellLang 的取值）。
    pub fn code(self) -> &'static str {
        match self {
            Self::ZhCn => "zh_cn",
            Self::ZhTw => "zh_tw",
            Self::En => "en",
            Self::Ja => "ja",
            Self::Es => "es",
        }
    }

    /// 从窗口语言代号还原档位：认不出的值回简中（基准语，现状行为）。
    pub fn from_code(code: &str) -> Self {
        match code {
            "zh_tw" => Self::ZhTw,
            "en" => Self::En,
            "ja" => Self::Ja,
            "es" => Self::Es,
            _ => Self::ZhCn,
        }
    }

    /// 全部档位（供设置页枚举与自动检查遍历）。
    pub fn all() -> [Lang; 5] {
        [Self::ZhCn, Self::ZhTw, Self::En, Self::Ja, Self::Es]
    }
}

// ---------------- 系统显示语言映射（纯函数，自动检查覆盖） ----------------

/// Windows 语言 ID（LANGID）→ 界面语言：
/// - 中文（0x04）：繁体子语言白名单（台湾 0x0404、香港 0x0C04、澳门 0x1404、
///   繁体通用 0x7C04）映射繁中，其余中文子语言（含未知新增值）映射简中；
/// - 日语（0x11，如 ja-JP 0x0411）映射日语；
/// - 西班牙语（0x0A，如 es-ES 0x0C0A / es-MX 0x080A 等各地区）映射西班牙语；
/// - 其余语言映射英文。
pub fn lang_from_langid(raw: u16) -> Lang {
    let primary = raw & 0x03ff;
    match primary {
        0x04 => {
            let sublang = raw >> 10;
            match sublang {
                // 台湾（0x01）/ 香港（0x03）/ 澳门（0x05）/ 繁体通用（0x1F）→ 繁中。
                0x01 | 0x03 | 0x05 | 0x1F => Lang::ZhTw,
                // 其余中文子语言（大陆 0x02、新加坡 0x04、未知新增值）→ 简中。
                _ => Lang::ZhCn,
            }
        }
        0x11 => Lang::Ja,
        0x0A => Lang::Es,
        _ => Lang::En,
    }
}

/// 类 Unix 环境变量值（LC_ALL / LC_MESSAGES / LANG，如 "zh_CN.UTF-8"、
/// "ja_JP.UTF-8"、"es_MX.UTF-8"）→ 界面语言：编码后缀（点号之后）剥掉再比；
/// zh_Hant / zh_TW / zh_HK / zh_MO → 繁中，其余 zh → 简中，ja → 日语，
/// es → 西班牙语，其余（含 "C" 与 "POSIX"）→ 英文。
pub fn lang_from_env_value(value: &str) -> Lang {
    let base = value
        .split(['.', '@'])
        .next()
        .unwrap_or("")
        .trim()
        .to_lowercase()
        .replace('-', "_");
    match base.as_str() {
        "zh_tw" | "zh_hant" | "zh_hk" | "zh_mo" => Lang::ZhTw,
        _ if base.starts_with("zh_hant") => Lang::ZhTw,
        _ if base.starts_with("zh") => Lang::ZhCn,
        "ja" => Lang::Ja,
        _ if base.starts_with("ja_") => Lang::Ja,
        "es" => Lang::Es,
        _ if base.starts_with("es_") => Lang::Es,
        _ => Lang::En,
    }
}

// ---------------- 词典 ----------------

/// 词条编号：桌面端与托盘、后台报错用到的每句固定文案一项。
/// 简中列与改动前的原句逐字一致（现状行为即简中）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    // ---- 托盘右键菜单 ----
    TrayTest,
    TrayShowLast,
    TrayPendingList,
    TrayHistory,
    TrayWakeSnoozed,
    TrayMute,
    TrayMute30,
    TrayMute60,
    TrayMute180,
    TrayPauseResume,
    TrayUnmute,
    TrayMeeting,
    TrayMeeting30,
    TrayMeeting60,
    TrayMeeting120,
    TrayMeetingOff,
    TrayMainUi,
    TrayQuit,
    // ---- 常驻小窗标题 ----
    MaskWindowTitle,
    CapsuleWindowTitle,
    GlowWindowTitle,
    // ---- 配额用量告警与重置 ----
    QuotaWindowWeekly,
    QuotaWindowDaily,
    QuotaWindowHours,
    QuotaTierBelow,
    QuotaRemaining,
    QuotaResetSuffix,
    QuotaWindowResetNoData,
    QuotaDataSource,
    QuotaResetDoneTitle,
    QuotaResetDoneMsg,
    // ---- 倒计时与重置时刻 ----
    CountdownPastReset,
    CountdownUnder30Min,
    CountdownAbout30Min,
    CountdownAboutHours,
    // ---- 测试提醒 ----
    TestTitle,
    TestMessage,
    TestSpeech,
    // ---- 主界面：额度空态与跳回报错 ----
    QuotaNoSnapshot,
    QuotaNoCodex,
    JumpNoId,
    JumpNotFound,
    JumpHistoryNotFound,
    // ---- 音频校验报错（sound.rs 9 处） ----
    SndOnlyWavMp3,
    SndCannotRead,
    SndNotFile,
    SndEmptyFile,
    SndTooLarge,
    SndWavBroken,
    SndMkdirFailed,
    SndBadName,
    SndCopyFailed,
    SndPickUnsupported,
    // ---- 系统文件选择框（设置导入导出与选提示音共用） ----
    FilterJson,
    FilterCsv,
    FilterMarkdown,
    FilterAudio,
    DlgOpenGenericFailed,
    DlgSaveFailed,
    DlgPickFailed,
    DlgSaveShowError,
    DlgPickShowError,
    DlgCrashed,
    DlgPickCrashed,
    DlgSaveGetResultFailed,
    DlgGetFileFailed,
    DlgGetPathFailed,
    DlgPathNotUnicode,
    DlgUnsupportedPlatform,
    DlgTitleExportSettings,
    DlgTitleImportSettings,
    DlgTitleExportHistoryCsv,
    DlgTitleExportHistoryJson,
    DlgTitleExportHistoryMd,
    PresetUnknown,
    DlgTitlePickSound,
    DlgOkUseSound,
    // ---- 设置导入 / 导出 / 保存报错 ----
    ImportNotJson,
    ImportNotSettings,
    ImportNoKnownKeys,
    ImportInvalidValue,
    ImportReadFailed,
    ExportTidyFailed,
    ExportBoxError,
    ExportRunError,
    PickBoxError,
    WriteFailed,
    CsvNoHistory,
    AutostartFailed,
    AutostartBackendMissing,
    AutostartUnsupported,
    // ---- CSV 导出表头 ----
    CsvTime,
    CsvAgent,
    CsvType,
    CsvTitle,
    CsvProject,
    CsvMessage,
    CsvDuplicates,
    CsvWorkingDir,
    // ---- 占位词（旧数据现场翻译；留底仍存简中原词） ----
    PlaceholderLocal,
    PlaceholderUnnamedProject,
    PlaceholderHidden,
    PlaceholderUnnamedConversation,
    AgentGeneric,
    AgentFallback,
    // ---- 事件标签（与 core::event::event_label 的简中值一一对应） ----
    EventCompleted,
    EventNeedsInput,
    EventError,
    EventUsage,
    EventNotify,
    // ---- 语音播报话术（与 core::event::event_speech 的简中值一一对应） ----
    SpeechCompleted,
    SpeechNeedsInput,
    SpeechError,
    SpeechUsage,
    SpeechGeneric,
    SpeechFmtStandard,
    SpeechFmtWithProject,
    SpeechDetailsConfirm,
    SpeechDetailsReason,
    // ---- 工具确认拼句（跨进程拆传，按当前语言现场组装） ----
    ToolConfirmHead,
    // ---- 设置页「试念」示例句 ----
    VoicePreview,
    // ---- 对话接入服务（agentbell-mcp）：工具与参数描述、报错 ----
    McpToolNotifyDesc,
    McpToolNotifyAgent,
    McpToolNotifyEvent,
    McpToolNotifyTitle,
    McpToolNotifyMessage,
    McpToolNotifySessionId,
    McpToolNotifyCwd,
    McpToolStatusDesc,
    McpToolAckDesc,
    McpToolListPendingDesc,
    McpToolMuteDesc,
    McpToolMuteMinutes,
    McpToolAckOneDesc,
    McpToolAckOneId,
    McpToolPauseDesc,
    McpToolPausePaused,
    McpToolMeetingDesc,
    McpToolMeetingMinutes,
    McpToolSnoozeDesc,
    McpToolSnoozeMinutes,
    McpToolSnoozeId,
    McpToolWakeSnoozedDesc,
    McpToolWakeSnoozedId,
    McpToolRecentHistoryDesc,
    McpToolRecentHistoryDays,
    McpToolRecentHistoryAgent,
    McpToolRecentHistoryProject,
    McpToolRecentHistoryKeyword,
    McpToolRecentHistoryLimit,
    McpToolActivityStatsDesc,
    McpToolActivityStatsDays,
    McpToolActivityStatsFormat,
    McpErrMissingCallName,
    McpErrUnknownMethod,
    McpErrUnknownTool,
    McpErrUnsupportedEvent,
    McpErrBackendUnreachable,
    McpErrInvalidParams,
    McpErrInvalidRequest,
    McpErrParseError,
    // ---- 后台管道与托盘状态 ----
    PipeUiNotReady,
    PipeBadOpenView,
    PipeBadOpenTab,
    TrayTipIdle,
    TrayTipPending,
    TrayTipMuted,
    TrayTipPaused,
    TrayTipMeeting,
    TrayTipSep,
}

/// 取一条词条的五个语言版本：(简中, 繁中, 英文, 日语, 西班牙语)。
/// 简中列保持与改动前逐字一致。
const fn entry(
    key: Key,
) -> (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
) {
    match key {
        // ---- 托盘右键菜单 ----
        Key::TrayTest => (
            "发送测试提醒",
            "傳送測試提醒",
            "Send a test reminder",
            "テスト通知を送信",
            "Enviar recordatorio de prueba",
        ),
        Key::TrayShowLast => (
            "显示最后一条",
            "顯示最後一筆",
            "Show last reminder",
            "最後の通知を表示",
            "Mostrar último recordatorio",
        ),
        Key::TrayPendingList => (
            "待处理列表",
            "待處理清單",
            "Pending reminders",
            "未対応リスト",
            "Recordatorios pendientes",
        ),
        Key::TrayHistory => (
            "历史提醒",
            "歷史提醒",
            "Reminder history",
            "通知履歴",
            "Historial de recordatorios",
        ),
        Key::TrayWakeSnoozed => (
            "唤醒已延后提醒",
            "喚醒已延後提醒",
            "Wake snoozed reminders",
            "スヌーズ中の通知を再開",
            "Despertar pospuestos",
        ),
        Key::TrayMute => ("静音", "靜音", "Mute", "ミュート", "Silenciar"),
        Key::TrayMute30 => (
            "静音 30 分钟",
            "靜音 30 分鐘",
            "Mute for 30 minutes",
            "30 分間ミュート",
            "Silenciar 30 minutos",
        ),
        Key::TrayMute60 => (
            "静音 1 小时",
            "靜音 1 小時",
            "Mute for 1 hour",
            "1 時間ミュート",
            "Silenciar 1 hora",
        ),
        Key::TrayMute180 => (
            "静音 3 小时",
            "靜音 3 小時",
            "Mute for 3 hours",
            "3 時間ミュート",
            "Silenciar 3 horas",
        ),
        Key::TrayPauseResume => (
            "暂停/恢复（不限时）",
            "暫停／恢復（不限時）",
            "Pause / Resume (no time limit)",
            "一時停止／再開（無期限）",
            "Pausar / Reanudar (sin límite)",
        ),
        Key::TrayUnmute => (
            "取消静音",
            "取消靜音",
            "Unmute",
            "ミュート解除",
            "Activar sonido",
        ),
        Key::TrayMeeting => (
            "会议模式",
            "會議模式",
            "Meeting mode",
            "会議モード",
            "Modo reunión",
        ),
        Key::TrayMeeting30 => (
            "会议模式 · 本次 30 分钟",
            "會議模式 · 本次 30 分鐘",
            "Meeting mode · 30 minutes",
            "会議モード · 30 分",
            "Modo reunión · 30 minutos",
        ),
        Key::TrayMeeting60 => (
            "会议模式 · 本次 1 小时",
            "會議模式 · 本次 1 小時",
            "Meeting mode · 1 hour",
            "会議モード · 1 時間",
            "Modo reunión · 1 hora",
        ),
        Key::TrayMeeting120 => (
            "会议模式 · 本次 2 小时",
            "會議模式 · 本次 2 小時",
            "Meeting mode · 2 hours",
            "会議モード · 2 時間",
            "Modo reunión · 2 horas",
        ),
        Key::TrayMeetingOff => (
            "关闭会议模式",
            "關閉會議模式",
            "Turn off meeting mode",
            "会議モードをオフ",
            "Desactivar modo reunión",
        ),
        Key::TrayMainUi => (
            "主界面",
            "主畫面",
            "Main window",
            "メイン画面",
            "Ventana principal",
        ),
        Key::TrayQuit => (
            "退出 AgentBell",
            "結束 AgentBell",
            "Quit AgentBell",
            "AgentBell を終了",
            "Salir de AgentBell",
        ),
        // ---- 常驻小窗标题 ----
        Key::MaskWindowTitle => (
            "AgentBell 全屏提醒",
            "AgentBell 全螢幕提醒",
            "AgentBell fullscreen reminder",
            "AgentBell 全画面リマインダー",
            "Recordatorio a pantalla completa de AgentBell",
        ),
        Key::CapsuleWindowTitle => (
            "AgentBell 悬浮胶囊",
            "AgentBell 懸浮膠囊",
            "AgentBell floating capsule",
            "AgentBell フローティングカプセル",
            "Cápsula flotante de AgentBell",
        ),
        Key::GlowWindowTitle => (
            "AgentBell 边缘光晕",
            "AgentBell 邊緣光暈",
            "AgentBell edge glow",
            "AgentBell 画面端グロー",
            "Brillo de borde de AgentBell",
        ),
        // ---- 配额用量告警与重置 ----
        Key::QuotaWindowWeekly => (
            "每周额度",
            "每週額度",
            "Weekly quota",
            "週間クォータ",
            "Cuota semanal",
        ),
        Key::QuotaWindowDaily => (
            "每日额度",
            "每日額度",
            "Daily quota",
            "日間クォータ",
            "Cuota diaria",
        ),
        Key::QuotaWindowHours => (
            "{} 小时额度",
            "{} 小時額度",
            "{}-hour quota",
            "{} 時間クォータ",
            "Cuota de {} horas",
        ),
        Key::QuotaTierBelow => (
            "不足 {}%",
            "不足 {}%",
            " below {}%",
            "が {}% 未満",
            " por debajo del {}%",
        ),
        Key::QuotaRemaining => (
            "{0}剩余约 {1}%",
            "{0}剩餘約 {1}%",
            "{0}: about {1}% left",
            "{0}の残り約 {1}%",
            "{0}: queda aprox. {1}%",
        ),
        Key::QuotaResetSuffix => (
            "后重置",
            "後重置",
            "until reset",
            "後にリセット",
            "para el reinicio",
        ),
        Key::QuotaWindowResetNoData => (
            "（窗口已重置，等待新数据）",
            "（額度週期已重設，等待新資料）",
            " (window has reset, waiting for fresh data)",
            "（期間リセット済み、新しいデータを待機中）",
            " (ventana reiniciada, esperando datos nuevos)",
        ),
        Key::QuotaDataSource => (
            "。数据取自 {} 写在本机的会话记录，仅供参考。",
            "。資料取自 {} 寫在本機的對話紀錄，僅供參考。",
            ". Figures come from {} session logs on this machine, for reference only.",
            "。この PC 上の {} セッションログから取得した参考値です。",
            ". Datos tomados de los registros locales de {}, solo como referencia.",
        ),
        Key::QuotaResetDoneTitle => (
            "{}已重置",
            "{}已重置",
            "{} has been reset",
            "{}がリセットされました",
            "{} se ha reiniciado",
        ),
        Key::QuotaResetDoneMsg => (
            "{0}已重置回满，可以继续使用了。数据取自 {1} 写在本机的会话记录，仅供参考。",
            "{0}已重置回滿，可以繼續使用了。資料取自 {1} 寫在本機的對話紀錄，僅供參考。",
            "{0} has been refilled and is ready to use. Figures come from {1} session logs on this machine, for reference only.",
            "{0}が回復し、再び利用できます。この PC 上の {1} セッションログから取得した参考値です。",
            "{0} se ha restablecido y ya está disponible. Datos de los registros locales de {1}, solo como referencia.",
        ),
        // ---- 倒计时与重置时刻 ----
        Key::CountdownPastReset => (
            "已过重置时刻",
            "已過重置時刻",
            "past reset time",
            "リセット時刻を過ぎました",
            "pasada la hora de reinicio",
        ),
        Key::CountdownUnder30Min => (
            "不足 30 分钟",
            "不足 30 分鐘",
            "less than 30 minutes",
            "30 分未満",
            "menos de 30 minutos",
        ),
        Key::CountdownAbout30Min => (
            "约 30 分钟",
            "約 30 分鐘",
            "about 30 minutes",
            "約 30 分",
            "aprox. 30 minutos",
        ),
        Key::CountdownAboutHours => (
            "约 {} 小时",
            "約 {} 小時",
            "about {} hours",
            "約 {} 時間",
            "aprox. {} horas",
        ),
        // ---- 测试提醒 ----
        Key::TestTitle => (
            "测试提醒：链路正常",
            "測試提醒：鏈路正常",
            "Test reminder: pipeline OK",
            "テスト通知：正常に動作中",
            "Recordatorio de prueba: todo correcto",
        ),
        Key::TestMessage => (
            "如果你看到了这张卡片并听到了语音，说明提醒链路正常。",
            "如果你看到這張卡片並聽到語音，表示提醒鏈路正常。",
            "If you can see this card and hear the voice, the reminder pipeline is working.",
            "このカードが見えて音声が聞こえていれば、通知経路は正常です。",
            "Si ves esta tarjeta y escuchas la voz, el sistema de avisos funciona bien.",
        ),
        Key::TestSpeech => (
            "AgentBell 测试提醒，链路正常",
            "AgentBell 測試提醒，鏈路正常",
            "AgentBell test reminder, pipeline working",
            "AgentBell テスト通知、正常に動作しています",
            "Recordatorio de prueba de AgentBell, todo funciona correctamente",
        ),
        // ---- 主界面：额度空态与跳回报错 ----
        Key::QuotaNoSnapshot => (
            "最近的 Codex 会话文件里还没有可用的额度快照（可能久未使用或用 API Key 登录）",
            "最近的 Codex 對話檔案裡還沒有可用的額度快照（可能很久沒用，或用 API Key 登入）",
            "No usable quota snapshot in recent Codex session files (idle for a while, or signed in with an API key)",
            "最近の Codex セッションファイルに有効なクォータ情報がありません（しばらく未使用か API キーでログイン中の可能性）",
            "No hay datos de cuota recientes en los archivos de Codex (sin uso reciente o sesión con API Key)",
        ),
        Key::QuotaNoCodex => (
            "本机没有安装 Codex，没有额度数据可看",
            "本機沒有安裝 Codex，沒有額度資料可看",
            "Codex is not installed on this machine, so there is no quota data",
            "この PC に Codex がインストールされていないため、クォータ情報はありません",
            "Codex no está instalado en este equipo; no hay datos de cuota",
        ),
        Key::JumpNoId => (
            "没有指定要跳回的提醒编号",
            "沒有指定要跳回的提醒編號",
            "No reminder number given to jump back to",
            "ジャンプ先の通知番号が指定されていません",
            "No se indicó el identificador del recordatorio",
        ),
        Key::JumpNotFound => (
            "没找到这条提醒，或它的落点打不开",
            "找不到這筆提醒，或它的落點打不開",
            "Reminder not found, or its target could not be opened",
            "該当する通知が見つからないか、移動先を開けません",
            "No se encontró el recordatorio o no se pudo abrir su destino",
        ),
        Key::JumpHistoryNotFound => (
            "历史里没找到这条记录，或它的落点打不开",
            "歷史裡找不到這筆紀錄，或它的落點打不開",
            "Entry not found in history, or its target could not be opened",
            "履歴に該当する記録が見つからないか、移動先を開けません",
            "No se encontró el registro en el historial o no se pudo abrir su destino",
        ),
        // ---- 音频校验报错（sound.rs 9 处 + 非平台提示） ----
        Key::SndOnlyWavMp3 => (
            "只支持 WAV 或 MP3 音频",
            "只支援 WAV 或 MP3 音訊",
            "Only WAV or MP3 audio is supported",
            "WAV または MP3 形式の音声のみ対応しています",
            "Solo se admiten archivos de audio WAV o MP3",
        ),
        Key::SndCannotRead => (
            "读不到这个文件",
            "讀不到這個檔案",
            "Cannot read this file",
            "このファイルを読み込めません",
            "No se puede leer este archivo",
        ),
        Key::SndNotFile => (
            "这不是一个文件",
            "這不是一個檔案",
            "This is not a file",
            "ファイルではありません",
            "Esto no es un archivo",
        ),
        Key::SndEmptyFile => (
            "这个文件是空的",
            "這個檔案是空的",
            "This file is empty",
            "このファイルは空です",
            "Este archivo está vacío",
        ),
        Key::SndTooLarge => (
            "文件超过 10 MB（{} MB），换一段短一点的音效吧",
            "檔案超過 10 MB（{} MB），換一段短一點的音效吧",
            "The file is over 10 MB ({} MB); pick a shorter sound clip",
            "ファイルが 10 MB を超えています（{} MB）。もう少し短い音声を選んでください",
            "El archivo supera los 10 MB ({} MB); elige un sonido más corto",
        ),
        Key::SndWavBroken => (
            "这个 WAV 文件内容不完整或已损坏",
            "這個 WAV 檔案內容不完整或已損壞",
            "This WAV file is incomplete or corrupted",
            "この WAV ファイルは不完全か破損しています",
            "Este archivo WAV está incompleto o dañado",
        ),
        Key::SndMkdirFailed => (
            "创建目录失败：{}",
            "建立資料夾失敗：{}",
            "Failed to create folder: {}",
            "フォルダーの作成に失敗しました：{}",
            "No se pudo crear la carpeta: {}",
        ),
        Key::SndBadName => (
            "文件名不可用",
            "檔名不可用",
            "File name is not usable",
            "ファイル名を使用できません",
            "El nombre del archivo no es válido",
        ),
        Key::SndCopyFailed => (
            "复制音频失败：{}",
            "複製音訊失敗：{}",
            "Failed to copy the audio: {}",
            "音声のコピーに失敗しました：{}",
            "No se pudo copiar el audio: {}",
        ),
        Key::SndPickUnsupported => (
            "当前平台暂不支持在设置页选择本地音频",
            "目前平台暫不支援在設定頁選擇本機音訊",
            "Choosing a local audio file is not supported on this platform",
            "このプラットフォームでは設定画面からローカル音声を選択できません",
            "Esta plataforma no admite elegir archivos de audio locales desde ajustes",
        ),
        // ---- 系统文件选择框 ----
        Key::FilterJson => (
            "JSON 文件",
            "JSON 檔案",
            "JSON files",
            "JSON ファイル",
            "Archivos JSON",
        ),
        Key::FilterCsv => (
            "CSV 文件",
            "CSV 檔案",
            "CSV files",
            "CSV ファイル",
            "Archivos CSV",
        ),
        Key::FilterMarkdown => (
            "Markdown 文件",
            "Markdown 檔案",
            "Markdown files",
            "Markdown ファイル",
            "Archivos Markdown",
        ),
        Key::FilterAudio => (
            "音频文件",
            "音訊檔案",
            "Audio files",
            "音声ファイル",
            "Archivos de audio",
        ),
        Key::DlgOpenGenericFailed => (
            "打不开文件对话框：{}",
            "打不開檔案對話框：{}",
            "Cannot open the file dialog: {}",
            "ファイルダイアログを開けません：{}",
            "No se puede abrir el cuadro de diálogo de archivo: {}",
        ),
        Key::DlgSaveFailed => (
            "打不开保存文件框：{}",
            "打不開儲存檔案對話框：{}",
            "Cannot open the save dialog: {}",
            "保存ダイアログを開けません：{}",
            "No se puede abrir el cuadro para guardar: {}",
        ),
        Key::DlgPickFailed => (
            "打不开选择文件框：{}",
            "打不開選擇檔案對話框：{}",
            "Cannot open the pick dialog: {}",
            "ファイル選択ダイアログを開けません：{}",
            "No se puede abrir el selector de archivos: {}",
        ),
        Key::DlgSaveShowError => (
            "保存文件框出错：{}",
            "儲存檔案對話框出錯：{}",
            "Save dialog error: {}",
            "保存ダイアログでエラーが発生しました：{}",
            "Error en el cuadro de guardado: {}",
        ),
        Key::DlgPickShowError => (
            "选择文件框出错：{}",
            "選擇檔案對話框出錯：{}",
            "Pick dialog error: {}",
            "ファイル選択ダイアログでエラーが発生しました：{}",
            "Error en el selector de archivos: {}",
        ),
        Key::DlgCrashed => (
            "文件对话框异常退出：{}",
            "檔案對話框異常結束：{}",
            "File dialog exited unexpectedly: {}",
            "ファイルダイアログが予期せず終了しました：{}",
            "El cuadro de diálogo se cerró inesperadamente: {}",
        ),
        Key::DlgPickCrashed => (
            "文件选择框异常退出：{}",
            "檔案選擇框異常結束：{}",
            "File picker exited unexpectedly: {}",
            "ファイル選択ダイアログが予期せず終了しました：{}",
            "El selector de archivos se cerró inesperadamente: {}",
        ),
        Key::DlgSaveGetResultFailed => (
            "取保存位置失败：{}",
            "取得儲存位置失敗：{}",
            "Failed to get the save location: {}",
            "保存先の取得に失敗しました：{}",
            "No se pudo obtener la ruta de guardado: {}",
        ),
        Key::DlgGetFileFailed => (
            "取文件失败：{}",
            "取得檔案失敗：{}",
            "Failed to get the file: {}",
            "ファイルの取得に失敗しました：{}",
            "No se pudo obtener el archivo: {}",
        ),
        Key::DlgGetPathFailed => (
            "取路径失败：{}",
            "取得路徑失敗：{}",
            "Failed to get the path: {}",
            "パスの取得に失敗しました：{}",
            "No se pudo obtener la ruta: {}",
        ),
        Key::DlgPathNotUnicode => (
            "路径不是有效的 Unicode",
            "路徑不是有效的 Unicode",
            "The path is not valid Unicode",
            "パスが有効な Unicode ではありません",
            "La ruta no es Unicode válido",
        ),
        Key::DlgUnsupportedPlatform => (
            "当前平台暂不支持文件选择框，见 docs/zh-CN/cross-platform.md",
            "目前平台暫不支援檔案選擇框，見 docs/zh-CN/cross-platform.md",
            "The file dialog is not supported on this platform, see docs/cross-platform.md",
            "このプラットフォームではファイルダイアログ未対応です（docs/cross-platform.md を参照）",
            "El cuadro de archivo no es compatible en esta plataforma; consulta docs/cross-platform.md",
        ),
        Key::DlgTitleExportSettings => (
            "导出设置",
            "匯出設定",
            "Export settings",
            "設定をエクスポート",
            "Exportar ajustes",
        ),
        Key::DlgTitleImportSettings => (
            "导入设置",
            "匯入設定",
            "Import settings",
            "設定をインポート",
            "Importar ajustes",
        ),
        Key::DlgTitleExportHistoryCsv => (
            "导出历史记录（表格 CSV）",
            "匯出歷史紀錄（表格 CSV）",
            "Export reminder history (spreadsheet CSV)",
            "通知履歴をエクスポート（CSV 表）",
            "Exportar historial (tabla CSV)",
        ),
        Key::DlgTitleExportHistoryJson => (
            "导出历史记录（原始 JSON）",
            "匯出歷史紀錄（原始 JSON）",
            "Export reminder history (raw JSON)",
            "通知履歴をエクスポート（生 JSON）",
            "Exportar historial (JSON sin procesar)",
        ),
        Key::DlgTitleExportHistoryMd => (
            "导出提醒摘要（Markdown）",
            "匯出提醒摘要（Markdown）",
            "Export reminder digest (Markdown)",
            "通知サマリーをエクスポート（Markdown）",
            "Exportar resumen de recordatorios (Markdown)",
        ),
        Key::PresetUnknown => (
            "未知预设：{}",
            "未知預設：{}",
            "Unknown preset: {}",
            "不明なプリセット：{}",
            "Ajuste preestablecido desconocido: {}",
        ),
        Key::DlgTitlePickSound => (
            "选择提示音",
            "選擇提示音",
            "Choose an alert sound",
            "通知音を選択",
            "Elegir sonido de aviso",
        ),
        Key::DlgOkUseSound => (
            "使用这个音频",
            "使用這個音效",
            "Use this audio",
            "この音声を使う",
            "Usar este audio",
        ),
        // ---- 设置导入 / 导出 / 保存报错 ----
        Key::ImportNotJson => (
            "这个文件不是有效的 JSON：{}",
            "這個檔案不是有效的 JSON：{}",
            "This file is not valid JSON: {}",
            "有効な JSON ファイルではありません：{}",
            "Este archivo no es un JSON válido: {}",
        ),
        Key::ImportNotSettings => (
            "这个文件不是 AgentBell 的设置：内容不是一份配置对象",
            "這個檔案不是 AgentBell 的設定：內容不是一份設定物件",
            "This file is not AgentBell settings: the content is not a settings object",
            "AgentBell の設定ファイルではありません（設定オブジェクトではありません）",
            "Este archivo no es de ajustes de AgentBell: el contenido no es un objeto de configuración",
        ),
        Key::ImportNoKnownKeys => (
            "这个文件不是 AgentBell 的设置：里面没有认出任何一项本程序的配置",
            "這個檔案不是 AgentBell 的設定：裡面沒有認出任何一項本程式的設定",
            "This file is not AgentBell settings: none of this app's settings were recognized",
            "AgentBell の設定ファイルではありません（認識できる設定項目がありません）",
            "Este archivo no es de ajustes de AgentBell: no se reconoció ningún ajuste de la aplicación",
        ),
        Key::ImportInvalidValue => (
            "文件内容不是 AgentBell 的设置：{}",
            "檔案內容不是 AgentBell 的設定：{}",
            "The file content is not AgentBell settings: {}",
            "ファイル内容が AgentBell の設定と一致しません：{}",
            "El contenido no corresponde a ajustes de AgentBell: {}",
        ),
        Key::ImportReadFailed => (
            "读不了这个文件：{}",
            "讀不了這個檔案：{}",
            "Cannot read this file: {}",
            "ファイルを読み込めません：{}",
            "No se puede leer este archivo: {}",
        ),
        Key::ExportTidyFailed => (
            "整理设置失败：{}",
            "整理設定失敗：{}",
            "Failed to serialize settings: {}",
            "設定の整形に失敗しました：{}",
            "Error al preparar los ajustes: {}",
        ),
        Key::ExportBoxError => (
            "保存文件框异常：{}",
            "儲存檔案對話框異常：{}",
            "Save dialog error: {}",
            "保存ダイアログでエラー：{}",
            "Error del cuadro de guardado: {}",
        ),
        Key::ExportRunError => (
            "导出异常：{}",
            "匯出異常：{}",
            "Export failed: {}",
            "エクスポートに失敗しました：{}",
            "Error al exportar: {}",
        ),
        Key::PickBoxError => (
            "文件选择框异常：{}",
            "檔案選擇框異常：{}",
            "File picker error: {}",
            "ファイル選択でエラー：{}",
            "Error del selector de archivos: {}",
        ),
        Key::WriteFailed => (
            "写入文件失败：{}",
            "寫入檔案失敗：{}",
            "Failed to write the file: {}",
            "ファイルの書き込みに失敗しました：{}",
            "No se pudo escribir el archivo: {}",
        ),
        Key::CsvNoHistory => (
            "还没有可导出的历史记录",
            "還沒有可匯出的歷史紀錄",
            "No reminder history to export yet",
            "エクスポートできる通知履歴がまだありません",
            "Aún no hay historial de recordatorios para exportar",
        ),
        Key::AutostartFailed => (
            "开机自动启动设置失败：{}",
            "開機自動啟動設定失敗：{}",
            "Failed to set launch at startup: {}",
            "自動起動の設定に失敗しました：{}",
            "No se pudo configurar el inicio automático: {}",
        ),
        Key::AutostartBackendMissing => (
            "找不到后台程序文件",
            "找不到背景程式檔案",
            "The background executable was not found",
            "バックグラウンド実行ファイルが見つかりません",
            "No se encontró el ejecutable en segundo plano",
        ),
        Key::AutostartUnsupported => (
            "当前平台暂不支持在设置页开关开机自启，见 docs/zh-CN/cross-platform.md",
            "目前平台暫不支援在設定頁開關開機啟動，見 docs/zh-CN/cross-platform.md",
            "Toggling launch at startup is not supported on this platform, see docs/cross-platform.md",
            "このプラットフォームでは設定画面からの自動起動切替に未対応です（docs/cross-platform.md を参照）",
            "Esta plataforma no admite cambiar el inicio automático desde ajustes; consulta docs/cross-platform.md",
        ),
        // ---- CSV 导出表头 ----
        Key::CsvTime => (
            "发生时间",
            "發生時間",
            "Occurred at",
            "発生時刻",
            "Fecha y hora",
        ),
        Key::CsvAgent => ("助手", "助理", "Agent", "エージェント", "Asistente"),
        Key::CsvType => ("类型", "類型", "Type", "種類", "Tipo"),
        Key::CsvTitle => ("标题", "標題", "Title", "タイトル", "Título"),
        Key::CsvProject => ("项目", "專案", "Project", "プロジェクト", "Proyecto"),
        Key::CsvMessage => ("说明", "說明", "Message", "詳細", "Mensaje"),
        Key::CsvDuplicates => (
            "重复次数",
            "重複次數",
            "Duplicates",
            "重複回数",
            "Repeticiones",
        ),
        Key::CsvWorkingDir => (
            "工作目录",
            "工作資料夾",
            "Working directory",
            "作業フォルダー",
            "Carpeta de trabajo",
        ),
        // ---- 占位词（旧数据现场翻译；留底仍存简中原词） ----
        Key::PlaceholderLocal => (
            "本机",
            "本機",
            "This device",
            "この PC",
            "Este equipo",
        ),
        Key::PlaceholderUnnamedProject => (
            "未命名项目",
            "未命名專案",
            "Unnamed project",
            "無題プロジェクト",
            "Proyecto sin nombre",
        ),
        Key::PlaceholderHidden => ("已隐藏", "已隱藏", "Hidden", "非表示", "Oculto"),
        Key::PlaceholderUnnamedConversation => (
            "未命名对话",
            "未命名對話",
            "Unnamed conversation",
            "無題の会話",
            "Conversación sin título",
        ),
        Key::AgentGeneric => ("通用", "一般", "Generic", "汎用", "General"),
        Key::AgentFallback => (
            "智能体",
            "智慧型助理",
            "Assistant",
            "アシスタント",
            "Asistente",
        ),
        // ---- 事件标签 ----
        Key::EventCompleted => ("已完成", "已完成", "Completed", "完了", "Completado"),
        Key::EventNeedsInput => (
            "待处理",
            "待處理",
            "Needs input",
            "確認待ち",
            "Requiere confirmación",
        ),
        Key::EventError => ("异常", "異常", "Error", "エラー", "Error"),
        Key::EventUsage => (
            "用量告警",
            "用量警報",
            "Usage alert",
            "使用量アラート",
            "Alerta de cuota",
        ),
        Key::EventNotify => ("提醒", "提醒", "Notice", "お知らせ", "Aviso"),
        // ---- 语音播报话术（简中与 event_speech 逐字一致；念出来要自然成句） ----
        Key::SpeechCompleted => (
            "已完成",
            "已完成",
            "has finished",
            "が完了しました",
            "ha terminado",
        ),
        Key::SpeechNeedsInput => (
            "需要你确认",
            "需要你確認",
            "needs your input",
            "が確認を求めています",
            "necesita tu confirmación",
        ),
        Key::SpeechError => (
            "执行出错",
            "執行出錯",
            "hit an error",
            "でエラーが発生しました",
            "tuvo un error",
        ),
        Key::SpeechUsage => (
            "配额快用完了",
            "額度快用完了",
            "is running low on quota",
            "のクォータ残量が少なくなっています",
            "se está quedando sin cuota",
        ),
        Key::SpeechGeneric => (
            "发来一条提醒",
            "發來一條提醒",
            "sent a reminder",
            "から通知が届きました",
            "envió un recordatorio",
        ),
        // 播报句式模板：{0}=助手名、{1}=事件话术、{2}=对话标题、{3}=项目名。
        Key::SpeechFmtStandard => (
            "{0} {1}，对话《{2}》",
            "{0} {1}，對話《{2}》",
            "{0} {1} in conversation \"{2}\"",
            "{0}{1}。会話「{2}」",
            "{0} {1} en la conversación \"{2}\"",
        ),
        Key::SpeechFmtWithProject => (
            "{0} 在 {3} {1}，对话《{2}》",
            "{0} 在 {3} {1}，對話《{2}》",
            "{0} {1} in {3}, conversation \"{2}\"",
            "{3} で {0}{1}。会話「{2}」",
            "{0} {1} en {3}, conversación \"{2}\"",
        ),
        Key::SpeechDetailsConfirm => (
            "要确认的是",
            "要確認的是",
            "details",
            "確認内容",
            "detalle",
        ),
        Key::SpeechDetailsReason => ("原因是", "原因是", "reason", "理由", "motivo"),
        // ---- 工具确认拼句 ----
        Key::ToolConfirmHead => (
            "工具 {} 请求确认",
            "工具 {} 請求確認",
            "Tool {} needs your confirmation",
            "ツール {} の確認が必要です",
            "La herramienta {} necesita tu confirmación",
        ),
        // ---- 设置页「试念」示例句 ----
        Key::VoicePreview => (
            "AgentBell 语音试念，这是一句示例。",
            "AgentBell 語音試念，這是一句示例。",
            "AgentBell voice preview, this is a sample sentence.",
            "AgentBell の音声テストです。これはサンプルメッセージです。",
            "Prueba de voz de AgentBell, esta es una frase de ejemplo.",
        ),
        // ---- 对话接入服务（agentbell-mcp）----
        // 简中列与改动前 agentbell-mcp 写死的描述逐字一致。
        Key::McpToolNotifyDesc => (
            "向 AgentBell 发送一条提醒（完成/待处理/异常），由后台弹出置顶卡片并语音播报。需 agentbell.exe 正在运行。",
            "向 AgentBell 傳送一則提醒（完成／待處理／異常），由背景彈出置頂卡片並語音播報。需要 agentbell.exe 正在執行。",
            "Send a reminder to AgentBell (completed / needs_input / error); the background app pops up an always-on-top card and announces it by voice. agentbell.exe must be running.",
            "AgentBell に通知を送信します（完了／要対応／エラー）。バックグラウンドが最前面のカードを表示し、音声で読み上げます。agentbell.exe の起動が必要です。",
            "Envía un recordatorio a AgentBell (completed / needs_input / error); la aplicación en segundo plano muestra una tarjeta siempre visible y lo anuncia por voz. agentbell.exe debe estar en ejecución.",
        ),
        Key::McpToolNotifyAgent => (
            "智能体标识，如 codex、zcode、qoder、workbuddy、dsh",
            "智慧助理識別碼，如 codex、zcode、qoder、workbuddy、dsh",
            "Agent identifier, e.g. codex, zcode, qoder, workbuddy, dsh",
            "エージェント識別子（例：codex、zcode、qoder、workbuddy、dsh）",
            "Identificador del agente, p. ej. codex, zcode, qoder, workbuddy, dsh",
        ),
        Key::McpToolNotifyEvent => (
            "提醒类型，默认 completed",
            "提醒類型，預設 completed",
            "Reminder type, defaults to completed",
            "通知の種類（既定値は completed）",
            "Tipo de recordatorio; por defecto completed",
        ),
        Key::McpToolNotifyTitle => (
            "对话标题，建议 40 字以内",
            "對話標題，建議 40 字以內",
            "Conversation title, keep it within about 40 characters",
            "会話のタイトル（40 文字以内を推奨）",
            "Título de la conversación; se recomienda 40 caracteres o menos",
        ),
        Key::McpToolNotifyMessage => (
            "补充信息，200 字以内",
            "補充資訊，200 字以內",
            "Additional details, up to 200 characters",
            "補足情報（200 文字以内）",
            "Información adicional, hasta 200 caracteres",
        ),
        Key::McpToolNotifySessionId => (
            "会话 ID，用于去重",
            "工作階段 ID，用於去重",
            "Session ID, used for deduplication",
            "セッション ID（重複排除に使用）",
            "ID de sesión, se usa para evitar duplicados",
        ),
        Key::McpToolNotifyCwd => (
            "项目目录",
            "專案目錄",
            "Project directory",
            "プロジェクトのディレクトリ",
            "Directorio del proyecto",
        ),
        Key::McpToolStatusDesc => (
            "查询 AgentBell 后台状态：当前提醒、待处理数量、是否静音。",
            "查詢 AgentBell 背景狀態：目前提醒、待處理數量、是否靜音。",
            "Query the AgentBell background status: current reminder, pending count and mute state.",
            "AgentBell のバックグラウンド状態を照会します（現在の通知、未対応件数、ミュート状態）。",
            "Consulta el estado del servicio en segundo plano de AgentBell: recordatorio actual, pendientes y silencio.",
        ),
        Key::McpToolAckDesc => (
            "确认当前提醒，关闭卡片并清空待处理计数。",
            "確認目前提醒，關閉卡片並清空待處理計數。",
            "Acknowledge the current reminder: closes the card and clears the pending count.",
            "現在の通知を確認し、カードを閉じて未対応カウントをクリアします。",
            "Confirma el recordatorio actual: cierra la tarjeta y pone el contador de pendientes a cero.",
        ),
        Key::McpToolListPendingDesc => (
            "查看当前未确认的提醒摘要。",
            "查看目前未確認的提醒摘要。",
            "Show a summary of the reminders not yet acknowledged.",
            "未確認の通知の概要を表示します。",
            "Muestra un resumen de los recordatorios aún sin confirmar.",
        ),
        Key::McpToolMuteDesc => (
            "静音提示音与语音指定分钟数（缺省 30 分钟）；minutes 传 0 表示取消静音。卡片仍会显示。",
            "靜音提示音與語音指定分鐘數（預設 30 分鐘）；minutes 傳 0 表示取消靜音。卡片仍會顯示。",
            "Mute the alert sound and voice for a number of minutes (default 30); pass 0 to unmute. The card still shows.",
            "通知音と音声を指定した分数だけミュートします（既定 30 分）。minutes に 0 を渡すとミュート解除。カード自体は表示されます。",
            "Silencia el sonido de alerta y la voz durante los minutos indicados (30 por defecto); pasa 0 para reactivar el sonido. La tarjeta sigue apareciendo.",
        ),
        Key::McpToolMuteMinutes => (
            "静音时长（分钟），0 取消静音",
            "靜音時長（分鐘），0 取消靜音",
            "Mute duration in minutes; 0 unmutes",
            "ミュート時間（分）。0 で解除",
            "Duración del silencio en minutos; 0 reactiva el sonido",
        ),
        Key::McpToolAckOneDesc => (
            "按提醒 ID 确认单条待处理提醒，不影响其余待处理条目。",
            "依提醒 ID 確認單一待處理提醒，不影響其餘待處理項目。",
            "Acknowledge a single pending reminder by its ID without clearing the others.",
            "指定した ID の未対応通知を 1 件だけ確認します。他の通知には影響しません。",
            "Confirma un único recordatorio pendiente por su ID sin borrar los demás.",
        ),
        Key::McpToolAckOneId => (
            "要确认的提醒 ID（可从 list_pending 获取）",
            "要確認的提醒 ID（可從 list_pending 取得）",
            "Reminder ID to acknowledge (from list_pending)",
            "確認する通知の ID（list_pending で取得できます）",
            "ID del recordatorio a confirmar (obtenido de list_pending)",
        ),
        Key::McpToolPauseDesc => (
            "暂停或恢复 AgentBell 的声音与语音播报（不限时，卡片仍会弹出）。",
            "暫停或恢復 AgentBell 的聲音與語音播報（不限時，卡片仍會彈出）。",
            "Pause or resume AgentBell sound and voice alerts indefinitely (cards still appear).",
            "AgentBell の通知音と音声を一時停止または再開します（期限なし、カードは表示されます）。",
            "Pausa o reanuda indefinidamente el sonido y la voz de AgentBell (las tarjetas siguen apareciendo).",
        ),
        Key::McpToolPausePaused => (
            "true 暂停，false 恢复（缺省 true）",
            "true 暫停，false 恢復（預設 true）",
            "true to pause, false to resume (defaults to true)",
            "true で一時停止、false で再開（既定値は true）",
            "true para pausar, false para reanudar (por defecto true)",
        ),
        Key::McpToolMeetingDesc => (
            "开启或关闭会议模式（缺省 60 分钟；0 关闭）：不播报语音、提示音换成最轻一档、卡片仍会弹出。",
            "開啟或關閉會議模式（預設 60 分鐘；0 關閉）：不播報語音、提示音換成最輕一檔、卡片仍會彈出。",
            "Start or end meeting mode (default 60 minutes; 0 turns off): silences voice and softens alert sounds while keeping cards.",
            "会議モードを開始または終了します（既定 60 分、0 で終了）。音声を止め、通知音を控えめにしてカードは表示します。",
            "Activa o desactiva el modo reunión (60 minutos por defecto; 0 lo desactiva): silencia la voz y suaviza el sonido manteniendo las tarjetas.",
        ),
        Key::McpToolMeetingMinutes => (
            "会议模式时长（分钟），0 关闭",
            "會議模式時長（分鐘），0 關閉",
            "Meeting mode duration in minutes; 0 turns off",
            "会議モードの時間（分）。0 で終了",
            "Duración del modo reunión en minutos; 0 lo desactiva",
        ),
        Key::McpToolSnoozeDesc => (
            "将当前或指定 ID 的提醒延后 N 分钟再重新弹出与播报（默认 5 分钟，范围 1..=1440）。",
            "將目前或指定 ID 的提醒延後 N 分鐘再重新彈出與播報（預設 5 分鐘，範圍 1..=1440）。",
            "Snooze the current or specified reminder for N minutes before alerting again (default 5, range 1..=1440).",
            "現在または指定 ID の通知を N 分後に再通知します（既定 5 分、範囲 1..=1440）。",
            "Pospone el recordatorio actual o el indicado por ID durante N minutos (5 por defecto, rango 1..=1440).",
        ),
        Key::McpToolSnoozeMinutes => (
            "延后分钟数（1..=1440，缺省 5）",
            "延後分鐘數（1..=1440，預設 5）",
            "Minutes to snooze (1..=1440, default 5)",
            "スヌーズ時間（分、1..=1440、既定 5）",
            "Minutos para posponer (1..=1440, por defecto 5)",
        ),
        Key::McpToolSnoozeId => (
            "可选：要延后的提醒 ID（不传则延后当前/最新待处理提醒）",
            "可選：要延後的提醒 ID（不傳則延後目前／最新待處理提醒）",
            "Optional reminder ID to snooze (defaults to the current/latest pending reminder)",
            "任意：スヌーズする通知 ID（省略時は現在または最新の未対応通知）",
            "Opcional: ID del recordatorio a posponer (por defecto el actual o el pendiente más reciente)",
        ),
        Key::McpToolWakeSnoozedDesc => (
            "立即唤醒指定 ID 的已延后提醒；若省略 ID，则唤醒全部已延后提醒。",
            "立即喚醒指定 ID 的已延後提醒；若省略 ID，則喚醒全部已延後提醒。",
            "Wake a specific snoozed reminder by ID immediately, or wake all snoozed reminders if ID is omitted.",
            "指定した ID のスヌーズ中通知をすぐ再開します。ID を省略するとすべて再開します。",
            "Despertar de inmediato un recordatorio pospuesto por ID, o todos si se omite el ID.",
        ),
        Key::McpToolWakeSnoozedId => (
            "可选：要唤醒的已延后提醒 ID（不传则唤醒全部）",
            "可選：要喚醒的已延後提醒 ID（不傳則喚醒全部）",
            "Optional snoozed reminder ID to wake (defaults to waking all)",
            "任意：再開するスヌーズ通知の ID（省略時はすべて再開）",
            "Opcional: ID del recordatorio pospuesto a despertar (por defecto todos)",
        ),
        Key::McpToolRecentHistoryDesc => (
            "离线读取并筛选本机提醒历史（无需后台运行，按最新在前返回）。",
            "離線讀取並篩選本機提醒歷史（無需背景程式執行，依最新在前傳回）。",
            "Read and filter local reminder history offline (no daemon required; newest first).",
            "ローカルの通知履歴をオフラインで取得・絞り込みします（バックグラウンド不要、新しい順）。",
            "Lee y filtra el historial local de recordatorios sin conexión (no requiere el servicio en segundo plano; más recientes primero).",
        ),
        Key::McpToolRecentHistoryDays => (
            "可选：仅看最近 N 天（1..=90）",
            "可選：僅看最近 N 天（1..=90）",
            "Optional: include only the last N days (1..=90)",
            "任意：直近 N 日間に限定（1..=90）",
            "Opcional: incluir solo los últimos N días (1..=90)",
        ),
        Key::McpToolRecentHistoryAgent => (
            "可选：按助手标识筛选（如 codex、workbuddy）",
            "可選：依助理識別碼篩選（如 codex、workbuddy）",
            "Optional: filter by assistant id (e.g. codex, workbuddy)",
            "任意：アシスタント ID で絞り込み（例：codex、workbuddy）",
            "Opcional: filtrar por identificador de asistente (p. ej. codex, workbuddy)",
        ),
        Key::McpToolRecentHistoryProject => (
            "可选：按项目名或目录筛选",
            "可選：依專案名稱或目錄篩選",
            "Optional: filter by project name or directory",
            "任意：プロジェクト名またはディレクトリで絞り込み",
            "Opcional: filtrar por nombre o directorio del proyecto",
        ),
        Key::McpToolRecentHistoryKeyword => (
            "可选：按标题、正文或项目关键词筛选",
            "可選：依標題、內文或專案關鍵字篩選",
            "Optional: filter by keyword in title, message, or project",
            "任意：タイトル・本文・プロジェクトのキーワードで絞り込み",
            "Opcional: filtrar por palabra clave en título, mensaje o proyecto",
        ),
        Key::McpToolRecentHistoryLimit => (
            "可选：最多返回条数（1..=100，默认 20）",
            "可選：最多傳回筆數（1..=100，預設 20）",
            "Optional: maximum records to return (1..=100, default 20)",
            "任意：最大取得件数（1..=100、既定 20）",
            "Opcional: máximo de registros a devolver (1..=100, por defecto 20)",
        ),
        Key::McpToolActivityStatsDesc => (
            "离线汇总本机最近 N 天提醒活跃度，支持 JSON 指标或 Markdown 摘要（无需后台运行）。",
            "離線彙總本機最近 N 天提醒活躍度，支援 JSON 指標或 Markdown 摘要（無需背景程式執行）。",
            "Summarize local reminder activity for the last N days offline as JSON metrics or a Markdown digest (no daemon required).",
            "直近 N 日間のローカル通知アクティビティをオフラインで集計し、JSON または Markdown 形式で返します（バックグラウンド不要）。",
            "Resume la actividad local de recordatorios de los últimos N días sin conexión en JSON o Markdown (no requiere el servicio en segundo plano).",
        ),
        Key::McpToolActivityStatsDays => (
            "可选：统计天数（1..=90，默认 7）",
            "可選：統計天數（1..=90，預設 7）",
            "Optional: number of days to summarize (1..=90, default 7)",
            "任意：集計する日数（1..=90、既定 7）",
            "Opcional: número de días a resumir (1..=90, por defecto 7)",
        ),
        Key::McpToolActivityStatsFormat => (
            "可选：输出格式 json 或 markdown（默认 json）",
            "可選：輸出格式 json 或 markdown（預設 json）",
            "Optional: output format, json or markdown (default json)",
            "任意：出力形式 json または markdown（既定 json）",
            "Opcional: formato de salida, json o markdown (por defecto json)",
        ),
        Key::McpErrMissingCallName => (
            "缺少 tools/call.name",
            "缺少 tools/call.name",
            "Missing tools/call.name",
            "tools/call.name がありません",
            "Falta tools/call.name",
        ),
        Key::McpErrUnknownMethod => (
            "未知方法：{}",
            "未知方法：{}",
            "Unknown method: {}",
            "不明なメソッド：{}",
            "Método desconocido: {}",
        ),
        Key::McpErrUnknownTool => (
            "未知工具：{}",
            "未知工具：{}",
            "Unknown tool: {}",
            "不明なツール：{}",
            "Herramienta desconocida: {}",
        ),
        Key::McpErrUnsupportedEvent => (
            "不支持的事件类型：{}",
            "不支援的事件類型：{}",
            "Unsupported event type: {}",
            "対応していないイベントの種類：{}",
            "Tipo de evento no admitido: {}",
        ),
        Key::McpErrBackendUnreachable => (
            "后台未运行或不可达：{}",
            "背景未執行或無法連線：{}",
            "The background app is not running or unreachable: {}",
            "バックグラウンドが起動していないか到達できません：{}",
            "La aplicación en segundo plano no está en ejecución o no responde: {}",
        ),
        Key::McpErrInvalidParams => (
            "参数无效：{}",
            "參數無效：{}",
            "Invalid parameters: {}",
            "無効なパラメータ：{}",
            "Parámetros no válidos: {}",
        ),
        Key::McpErrInvalidRequest => (
            "请求格式无效：{}",
            "請求格式無效：{}",
            "Invalid request: {}",
            "無効なリクエスト：{}",
            "Solicitud no válida: {}",
        ),
        Key::McpErrParseError => (
            "JSON 解析失败：{}",
            "JSON 解析失敗：{}",
            "Parse error: {}",
            "JSON 解析エラー：{}",
            "Error de análisis JSON: {}",
        ),
        // ---- 后台管道与托盘状态 ----
        Key::PipeUiNotReady => (
            "后台界面还没就绪，稍后再试",
            "背景介面尚未就緒，請稍後再試",
            "The background UI is not ready yet; please try again shortly",
            "バックグラウンド UI の準備がまだできていません。少し待ってから再試行してください",
            "La interfaz en segundo plano aún no está lista; inténtalo de nuevo en un momento",
        ),
        Key::PipeBadOpenView => (
            "视图只认 overview / list / settings，收到「{}」",
            "檢視僅支援 overview / list / settings，收到「{}」",
            "View must be overview / list / settings, got \"{}\"",
            "ビューは overview / list / settings のみ指定できます（受信：\"{}\"）",
            "La vista debe ser overview / list / settings, se recibió \"{}\"",
        ),
        Key::PipeBadOpenTab => (
            "页签只认 pending / history / agents，收到「{}」",
            "分頁僅支援 pending / history / agents，收到「{}」",
            "Tab must be pending / history / agents, got \"{}\"",
            "タブは pending / history / agents のみ指定できます（受信：\"{}\"）",
            "La pestaña debe ser pending / history / agents, se recibió \"{}\"",
        ),
        Key::TrayTipIdle => (
            "AgentBell（空闲）",
            "AgentBell（閒置）",
            "AgentBell (idle)",
            "AgentBell（待機中）",
            "AgentBell (inactivo)",
        ),
        Key::TrayTipPending => (
            "{} 条待处理",
            "{} 則待處理",
            "{} pending",
            "未対応 {} 件",
            "{} pendientes",
        ),
        Key::TrayTipMuted => (
            "静音剩 {} 分钟",
            "靜音剩 {} 分鐘",
            "muted {} min left",
            "ミュート残り {} 分",
            "silencio ({} min restantes)",
        ),
        Key::TrayTipPaused => (
            "已暂停提醒",
            "已暫停提醒",
            "alerts paused",
            "通知を一時停止中",
            "alertas en pausa",
        ),
        Key::TrayTipMeeting => (
            "会议模式剩 {} 分钟",
            "會議模式剩 {} 分鐘",
            "meeting mode {} min left",
            "会議モード残り {} 分",
            "modo reunión ({} min restantes)",
        ),
        Key::TrayTipSep => ("，", "，", ", ", "、", ", "),
    }
}

/// 取词条：按语言返回那一句。简中列与改动前文案逐字一致。
pub fn t(key: Key, lang: Lang) -> &'static str {
    let (zh_cn, zh_tw, en, ja, es) = entry(key);
    match lang {
        Lang::ZhCn => zh_cn,
        Lang::ZhTw => zh_tw,
        Lang::En => en,
        Lang::Ja => ja,
        Lang::Es => es,
    }
}

/// 带一个占位值的词条组装（词内 "{}" 换成传入值）。
pub fn t1(key: Key, lang: Lang, value: &str) -> String {
    t(key, lang).replace("{}", value)
}

/// 带两个占位值的词条组装（单遍扫描替换 "{0}" 与 "{1}"，避免 first 内含 "{1}" 被二次替换）。
pub fn t2(key: Key, lang: Lang, first: &str, second: &str) -> String {
    let template = t(key, lang);
    let mut out = String::with_capacity(template.len() + first.len() + second.len());
    let mut rest = template;
    while let Some(pos) = rest.find('{') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        if let Some(tail) = after.strip_prefix("{0}") {
            out.push_str(first);
            rest = tail;
        } else if let Some(tail) = after.strip_prefix("{1}") {
            out.push_str(second);
            rest = tail;
        } else {
            out.push('{');
            rest = &after[1..];
        }
    }
    out.push_str(rest);
    out
}

// ---------------- 显示名与占位词的现场翻译 ----------------

/// 提醒类型标签：事件类型（completed / needs_input / error / usage / 其他）
/// 按当前语言出标签。与 [`event_label`]（简中静态版）同一套取值。
pub fn event_label_for(event: &str, lang: Lang) -> &'static str {
    match event {
        "completed" => t(Key::EventCompleted, lang),
        "needs_input" => t(Key::EventNeedsInput, lang),
        "error" => t(Key::EventError, lang),
        "usage" => t(Key::EventUsage, lang),
        _ => t(Key::EventNotify, lang),
    }
}

/// 提醒类型的语音话术：事件类型按当前语言出「念出来」的那一句。
pub fn event_speech_for(event: &str, lang: Lang) -> &'static str {
    match event {
        "completed" => t(Key::SpeechCompleted, lang),
        "needs_input" => t(Key::SpeechNeedsInput, lang),
        "error" => t(Key::SpeechError, lang),
        "usage" => t(Key::SpeechUsage, lang),
        _ => t(Key::SpeechGeneric, lang),
    }
}

/// 按留底里的简中标签现场翻译（旧历史数据出口用）：认不出的原样返回——
/// 自定义类型不硬凑，保留原文不机翻。
pub fn translate_event_label(lang: Lang, zh_label: &str) -> String {
    let key = match zh_label {
        "已完成" => Key::EventCompleted,
        "待处理" => Key::EventNeedsInput,
        "异常" => Key::EventError,
        "用量告警" => Key::EventUsage,
        "提醒" => Key::EventNotify,
        _ => return zh_label.to_string(),
    };
    t(key, lang).to_string()
}

/// 按留底里的简中助手名现场翻译：占位名（「通用」「智能体」）按语言出词，
/// 真实助手品牌名（ZCode / Codex / Claude Code 等）原样保留绝不机翻。
pub fn translate_agent_name(lang: Lang, zh_name: &str) -> String {
    let key = match zh_name {
        "通用" => Key::AgentGeneric,
        "智能体" => Key::AgentFallback,
        _ => return zh_name.to_string(),
    };
    t(key, lang).to_string()
}

/// 按留底里的简中占位项目名现场翻译：「本机」「未命名项目」「已隐藏」；
/// 真实项目目录名原样返回（Option::None 表示没有替换，调用方直接用原文）。
pub fn translate_project(lang: Lang, zh_project: &str) -> Option<&'static str> {
    match zh_project {
        "本机" => Some(t(Key::PlaceholderLocal, lang)),
        "未命名项目" => Some(t(Key::PlaceholderUnnamedProject, lang)),
        "已隐藏" => Some(t(Key::PlaceholderHidden, lang)),
        _ => None,
    }
}

/// 按留底里的简中占位标题现场翻译：仅当标题正好是「未命名对话」或以「未命名对话 · 」
/// 开头时按语言重拼前缀；其余标题（真实对话标题、项目名、外部原文）原样返回。
pub fn translate_title(lang: Lang, title: &str) -> String {
    if title == "未命名对话" {
        return t(Key::PlaceholderUnnamedConversation, lang).to_string();
    }
    if let Some(rest) = title.strip_prefix("未命名对话 · ") {
        return format!(
            "{} · {}",
            t(Key::PlaceholderUnnamedConversation, lang),
            rest
        );
    }
    title.to_string()
}

// ---------------- 工具确认句式的五语现场拼装 ----------------

/// 待确认的工具确认结构（跨进程拆传）：外部助手把「工具名 / 关键参数 / 理由」
/// 结构化送来，桌面端按当前语言现场拼句；旧数据没有这份结构时保底显示
/// 原本的 message 原文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ToolConfirm {
    /// 工具名（如 Bash / Edit / AskUserQuestion），外部原文不翻译。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// 关键参数列表（命令、文件路径、网址等），外部原文不翻译。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<String>,
    /// 助手给出的理由（如 Bash 的 description），外部原文不翻译。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ToolConfirm {
    /// 结构里有没有可拼的内容：空结构（无工具名也无参数理由）直接回 None，
    /// 由调用方保底显示原 message。
    pub fn is_empty(&self) -> bool {
        self.tool.is_none() && self.params.is_empty() && self.reason.is_none()
    }
}

/// 按当前语言拼出工具确认句式（纯逻辑，自动检查覆盖）。
pub fn tool_confirm_sentence(confirm: &ToolConfirm, lang: Lang) -> Option<String> {
    if confirm.is_empty() {
        return None;
    }
    let mut message = match &confirm.tool {
        Some(tool) => t1(Key::ToolConfirmHead, lang, tool),
        None => match lang {
            Lang::En => "A tool needs your confirmation".to_string(),
            Lang::ZhTw => "某個工具請求確認".to_string(),
            Lang::ZhCn => "某个工具请求确认".to_string(),
            Lang::Ja => "ツールの確認が必要です".to_string(),
            Lang::Es => "Una herramienta necesita tu confirmación".to_string(),
        },
    };
    let mut normalized_params: Vec<String> = Vec::new();
    for p in confirm.params.iter().take(3) {
        let p = crate::util::truncate(&crate::util::clean_text(p), 80);
        if !p.is_empty() && !normalized_params.contains(&p) {
            normalized_params.push(p);
        }
    }
    if !normalized_params.is_empty() {
        let joined = normalized_params.join(match lang {
            Lang::En | Lang::Es => ", ",
            Lang::Ja => "、",
            Lang::ZhCn | Lang::ZhTw => "，",
        });
        message.push_str(match lang {
            Lang::En | Lang::Es => ": ",
            Lang::ZhCn | Lang::ZhTw | Lang::Ja => "：",
        });
        message.push_str(&joined);
    }
    if let Some(reason) = confirm
        .reason
        .as_deref()
        .map(crate::util::clean_text)
        .filter(|s| !s.is_empty())
    {
        let reason = crate::util::truncate(&reason, 60);
        if !normalized_params.iter().any(|p| p == &reason) {
            message.push_str(&format!(
                "{}{}{}",
                match lang {
                    Lang::En | Lang::Es => " (",
                    Lang::ZhCn | Lang::ZhTw | Lang::Ja => "（",
                },
                reason,
                match lang {
                    Lang::En | Lang::Es => ")",
                    Lang::ZhCn | Lang::ZhTw | Lang::Ja => "）",
                }
            ));
        }
    }
    Some(crate::util::truncate(&message, 200))
}

/// 展示用的说明文案（纯逻辑）：带工具确认结构且结构非空时按当前语言现场
/// 重拼（参数与理由是外部原文，原样拼入）；没有结构（旧数据）或结构为空时
/// 原样返回留底里的 message——外部原文绝不机翻。
pub fn localize_message(lang: Lang, message: &str, confirm: Option<&ToolConfirm>) -> String {
    match confirm {
        Some(c) if !c.is_empty() => {
            tool_confirm_sentence(c, lang).unwrap_or_else(|| message.to_string())
        }
        _ => message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 语言代号往返：五档各自的代号能原样还原，认不出的回简中。
    #[test]
    fn lang_code_roundtrip() {
        for lang in Lang::all() {
            assert_eq!(Lang::from_code(lang.code()), lang);
        }
        assert_eq!(Lang::from_code("fr"), Lang::ZhCn, "认不出的代号回基准语");
        assert_eq!(Lang::from_code(""), Lang::ZhCn);
    }

    /// Windows 语言 ID 映射：繁中白名单 / 简中 / 日语 / 西班牙语各归各位，其余归英文。
    #[test]
    fn langid_maps_to_right_chinese_variant() {
        assert_eq!(lang_from_langid(0x0404), Lang::ZhTw, "zh-TW");
        assert_eq!(lang_from_langid(0x0C04), Lang::ZhTw, "zh-HK");
        assert_eq!(lang_from_langid(0x1404), Lang::ZhTw, "zh-MO");
        assert_eq!(lang_from_langid(0x7C04), Lang::ZhTw, "zh-Hant 通用");
        assert_eq!(lang_from_langid(0x0804), Lang::ZhCn, "zh-CN");
        assert_eq!(lang_from_langid(0x1004), Lang::ZhCn, "zh-SG");
        assert_eq!(lang_from_langid(0x0409), Lang::En, "en-US");
        assert_eq!(lang_from_langid(0x0411), Lang::Ja, "ja-JP");
        assert_eq!(lang_from_langid(0x0C0A), Lang::Es, "es-ES");
        assert_eq!(lang_from_langid(0x080A), Lang::Es, "es-MX");
        assert_eq!(lang_from_langid(0x040C), Lang::En, "fr-FR 未支持语言回英文");
        assert_eq!(
            lang_from_langid(0x1804),
            Lang::ZhCn,
            "未知中文子语言 0x06 → 简中"
        );
        assert_eq!(
            lang_from_langid(0xA004),
            Lang::ZhCn,
            "未知中文子语言 0x28 → 简中"
        );
        assert_eq!(
            lang_from_langid(0x4804),
            Lang::ZhCn,
            "子语言 0x12 不在繁中白名单"
        );
    }

    /// 类 Unix 环境变量值映射：编码后缀剥掉再比，五语各归各位。
    #[test]
    fn env_value_maps_to_right_language() {
        assert_eq!(lang_from_env_value("zh_CN.UTF-8"), Lang::ZhCn);
        assert_eq!(lang_from_env_value("zh_SG"), Lang::ZhCn);
        assert_eq!(lang_from_env_value("zh_TW"), Lang::ZhTw);
        assert_eq!(lang_from_env_value("zh_TW.UTF-8"), Lang::ZhTw);
        assert_eq!(lang_from_env_value("zh_HK"), Lang::ZhTw);
        assert_eq!(lang_from_env_value("zh_Hant"), Lang::ZhTw);
        assert_eq!(lang_from_env_value("ja_JP.UTF-8"), Lang::Ja);
        assert_eq!(lang_from_env_value("ja"), Lang::Ja);
        assert_eq!(lang_from_env_value("es_ES.UTF-8"), Lang::Es);
        assert_eq!(lang_from_env_value("es-MX"), Lang::Es);
        assert_eq!(lang_from_env_value("es"), Lang::Es);
        assert_eq!(lang_from_env_value("en_US.UTF-8"), Lang::En);
        assert_eq!(lang_from_env_value("fr_FR.UTF-8"), Lang::En);
        assert_eq!(lang_from_env_value("C"), Lang::En);
        assert_eq!(lang_from_env_value("POSIX"), Lang::En);
        assert_eq!(lang_from_env_value(""), Lang::En);
    }

    /// 词典五语齐全：每个词条五个语言版本都非空。
    #[test]
    fn every_entry_has_all_five_languages() {
        let keys = [
            Key::TrayTest,
            Key::TrayShowLast,
            Key::TrayPendingList,
            Key::TrayHistory,
            Key::TrayWakeSnoozed,
            Key::TrayMute,
            Key::TrayMute30,
            Key::TrayMute60,
            Key::TrayMute180,
            Key::TrayPauseResume,
            Key::TrayUnmute,
            Key::TrayMeeting,
            Key::TrayMeeting30,
            Key::TrayMeeting60,
            Key::TrayMeeting120,
            Key::TrayMeetingOff,
            Key::TrayMainUi,
            Key::TrayQuit,
            Key::MaskWindowTitle,
            Key::CapsuleWindowTitle,
            Key::GlowWindowTitle,
            Key::QuotaWindowWeekly,
            Key::QuotaWindowDaily,
            Key::QuotaWindowHours,
            Key::QuotaTierBelow,
            Key::QuotaRemaining,
            Key::QuotaResetSuffix,
            Key::QuotaWindowResetNoData,
            Key::QuotaDataSource,
            Key::QuotaResetDoneTitle,
            Key::QuotaResetDoneMsg,
            Key::CountdownPastReset,
            Key::CountdownUnder30Min,
            Key::CountdownAbout30Min,
            Key::CountdownAboutHours,
            Key::TestTitle,
            Key::TestMessage,
            Key::TestSpeech,
            Key::QuotaNoSnapshot,
            Key::QuotaNoCodex,
            Key::JumpNoId,
            Key::JumpNotFound,
            Key::JumpHistoryNotFound,
            Key::SndOnlyWavMp3,
            Key::SndCannotRead,
            Key::SndNotFile,
            Key::SndEmptyFile,
            Key::SndTooLarge,
            Key::SndWavBroken,
            Key::SndMkdirFailed,
            Key::SndBadName,
            Key::SndCopyFailed,
            Key::SndPickUnsupported,
            Key::FilterJson,
            Key::FilterCsv,
            Key::FilterMarkdown,
            Key::FilterAudio,
            Key::DlgOpenGenericFailed,
            Key::DlgSaveFailed,
            Key::DlgPickFailed,
            Key::DlgSaveShowError,
            Key::DlgPickShowError,
            Key::DlgCrashed,
            Key::DlgPickCrashed,
            Key::DlgSaveGetResultFailed,
            Key::DlgGetFileFailed,
            Key::DlgGetPathFailed,
            Key::DlgPathNotUnicode,
            Key::DlgUnsupportedPlatform,
            Key::DlgTitleExportSettings,
            Key::DlgTitleImportSettings,
            Key::DlgTitleExportHistoryCsv,
            Key::DlgTitleExportHistoryJson,
            Key::DlgTitleExportHistoryMd,
            Key::PresetUnknown,
            Key::DlgTitlePickSound,
            Key::DlgOkUseSound,
            Key::ImportNotJson,
            Key::ImportNotSettings,
            Key::ImportNoKnownKeys,
            Key::ImportInvalidValue,
            Key::ImportReadFailed,
            Key::ExportTidyFailed,
            Key::ExportBoxError,
            Key::ExportRunError,
            Key::PickBoxError,
            Key::WriteFailed,
            Key::CsvNoHistory,
            Key::AutostartFailed,
            Key::AutostartBackendMissing,
            Key::AutostartUnsupported,
            Key::CsvTime,
            Key::CsvAgent,
            Key::CsvType,
            Key::CsvTitle,
            Key::CsvProject,
            Key::CsvMessage,
            Key::CsvDuplicates,
            Key::CsvWorkingDir,
            Key::PlaceholderLocal,
            Key::PlaceholderUnnamedProject,
            Key::PlaceholderHidden,
            Key::PlaceholderUnnamedConversation,
            Key::AgentGeneric,
            Key::AgentFallback,
            Key::EventCompleted,
            Key::EventNeedsInput,
            Key::EventError,
            Key::EventUsage,
            Key::EventNotify,
            Key::SpeechCompleted,
            Key::SpeechNeedsInput,
            Key::SpeechError,
            Key::SpeechUsage,
            Key::SpeechGeneric,
            Key::SpeechFmtStandard,
            Key::SpeechFmtWithProject,
            Key::SpeechDetailsConfirm,
            Key::SpeechDetailsReason,
            Key::ToolConfirmHead,
            Key::VoicePreview,
            Key::McpToolNotifyDesc,
            Key::McpToolNotifyAgent,
            Key::McpToolNotifyEvent,
            Key::McpToolNotifyTitle,
            Key::McpToolNotifyMessage,
            Key::McpToolNotifySessionId,
            Key::McpToolNotifyCwd,
            Key::McpToolStatusDesc,
            Key::McpToolAckDesc,
            Key::McpToolListPendingDesc,
            Key::McpToolMuteDesc,
            Key::McpToolMuteMinutes,
            Key::McpToolAckOneDesc,
            Key::McpToolAckOneId,
            Key::McpToolPauseDesc,
            Key::McpToolPausePaused,
            Key::McpToolMeetingDesc,
            Key::McpToolMeetingMinutes,
            Key::McpToolSnoozeDesc,
            Key::McpToolSnoozeMinutes,
            Key::McpToolSnoozeId,
            Key::McpToolWakeSnoozedDesc,
            Key::McpToolWakeSnoozedId,
            Key::McpToolRecentHistoryDesc,
            Key::McpToolRecentHistoryDays,
            Key::McpToolRecentHistoryAgent,
            Key::McpToolRecentHistoryProject,
            Key::McpToolRecentHistoryKeyword,
            Key::McpToolRecentHistoryLimit,
            Key::McpToolActivityStatsDesc,
            Key::McpToolActivityStatsDays,
            Key::McpToolActivityStatsFormat,
            Key::McpErrMissingCallName,
            Key::McpErrUnknownMethod,
            Key::McpErrUnknownTool,
            Key::McpErrUnsupportedEvent,
            Key::McpErrBackendUnreachable,
            Key::McpErrInvalidParams,
            Key::McpErrInvalidRequest,
            Key::McpErrParseError,
            Key::PipeUiNotReady,
            Key::PipeBadOpenView,
            Key::PipeBadOpenTab,
            Key::TrayTipIdle,
            Key::TrayTipPending,
            Key::TrayTipMuted,
            Key::TrayTipPaused,
            Key::TrayTipMeeting,
            Key::TrayTipSep,
        ];
        for key in keys {
            let (zh_cn, zh_tw, en, ja, es) = entry(key);
            assert!(!zh_cn.is_empty(), "{key:?} 简中缺失");
            assert!(!zh_tw.is_empty(), "{key:?} 繁中缺失");
            assert!(!en.is_empty(), "{key:?} 英文缺失");
            assert!(!ja.is_empty(), "{key:?} 日语缺失");
            assert!(!es.is_empty(), "{key:?} 西班牙语缺失");
        }
    }

    /// 托盘词条五语抽查：简中与改动前逐字一致，繁中/英文/日语/西班牙语均自然成句。
    #[test]
    fn tray_entries_read_natively_in_all_five() {
        for lang in Lang::all() {
            assert_eq!(
                t(Key::TrayTest, lang),
                match lang {
                    Lang::ZhCn => "发送测试提醒",
                    Lang::ZhTw => "傳送測試提醒",
                    Lang::En => "Send a test reminder",
                    Lang::Ja => "テスト通知を送信",
                    Lang::Es => "Enviar recordatorio de prueba",
                }
            );
            assert_eq!(
                t(Key::TrayPendingList, lang),
                match lang {
                    Lang::ZhCn => "待处理列表",
                    Lang::ZhTw => "待處理清單",
                    Lang::En => "Pending reminders",
                    Lang::Ja => "未対応リスト",
                    Lang::Es => "Recordatorios pendientes",
                }
            );
            assert_eq!(
                t(Key::TrayQuit, lang),
                match lang {
                    Lang::ZhCn => "退出 AgentBell",
                    Lang::ZhTw => "結束 AgentBell",
                    Lang::En => "Quit AgentBell",
                    Lang::Ja => "AgentBell を終了",
                    Lang::Es => "Salir de AgentBell",
                }
            );
        }
        assert_eq!(t(Key::DlgTitleExportSettings, Lang::ZhTw), "匯出設定");
        assert_eq!(t(Key::DlgTitleImportSettings, Lang::ZhTw), "匯入設定");
        assert_eq!(t(Key::WriteFailed, Lang::ZhTw), "寫入檔案失敗：{}");
        assert_eq!(t(Key::SndOnlyWavMp3, Lang::ZhTw), "只支援 WAV 或 MP3 音訊");
    }

    /// 音频校验与导入导出报错五语抽查。
    #[test]
    fn error_entries_have_all_five_languages() {
        assert_eq!(t(Key::SndOnlyWavMp3, Lang::ZhCn), "只支持 WAV 或 MP3 音频");
        assert_eq!(t(Key::CsvNoHistory, Lang::ZhCn), "还没有可导出的历史记录");
        assert_eq!(
            t(Key::AutostartBackendMissing, Lang::ZhCn),
            "找不到后台程序文件"
        );
        assert_eq!(
            t(Key::JumpNotFound, Lang::ZhTw),
            "找不到這筆提醒，或它的落點打不開"
        );
        assert!(t(Key::ImportNotSettings, Lang::En).contains("AgentBell"));
        assert!(t(Key::ImportNotSettings, Lang::Ja).contains("AgentBell"));
        assert!(t(Key::ImportNotSettings, Lang::Es).contains("AgentBell"));
        assert_eq!(
            t1(Key::SndTooLarge, Lang::En, "12.3"),
            "The file is over 10 MB (12.3 MB); pick a shorter sound clip"
        );
    }

    /// 事件标签与占位词现场翻译：旧数据的简中原词按五语换新，
    /// 认不出的（自定义类型、真实目录名、品牌名）原样保留。
    #[test]
    fn display_names_translate_placeholders_only() {
        for lang in Lang::all() {
            assert_eq!(
                translate_event_label(lang, "已完成"),
                t(Key::EventCompleted, lang)
            );
            assert_eq!(
                translate_event_label(lang, "待处理"),
                t(Key::EventNeedsInput, lang)
            );
            assert_eq!(
                translate_event_label(lang, "异常"),
                t(Key::EventError, lang)
            );
            assert_eq!(
                translate_event_label(lang, "用量告警"),
                t(Key::EventUsage, lang)
            );
            assert_eq!(
                translate_event_label(lang, "提醒"),
                t(Key::EventNotify, lang)
            );
            assert_eq!(
                translate_agent_name(lang, "通用"),
                t(Key::AgentGeneric, lang)
            );
            assert_eq!(
                translate_agent_name(lang, "智能体"),
                t(Key::AgentFallback, lang)
            );
            assert_eq!(
                translate_project(lang, "本机"),
                Some(t(Key::PlaceholderLocal, lang))
            );
            assert_eq!(
                translate_project(lang, "未命名项目"),
                Some(t(Key::PlaceholderUnnamedProject, lang))
            );
            assert_eq!(
                translate_project(lang, "已隐藏"),
                Some(t(Key::PlaceholderHidden, lang))
            );
        }
        assert_eq!(translate_agent_name(Lang::ZhCn, "通用"), "通用");
        assert_eq!(translate_project(Lang::ZhCn, "已隐藏"), Some("已隐藏"));
        assert_eq!(translate_project(Lang::En, "agentbell"), None);
        assert_eq!(translate_project(Lang::Ja, "agentbell"), None);
        assert_eq!(translate_project(Lang::Es, "agentbell"), None);
        assert_eq!(translate_agent_name(Lang::En, "ZCode"), "ZCode");
        assert_eq!(translate_event_label(Lang::En, "自定义类型"), "自定义类型");
        assert_eq!(
            translate_agent_name(Lang::ZhTw, "Claude Code"),
            "Claude Code"
        );
    }

    /// 占位标题：只有「未命名对话 · 短号」整体换前缀，短号原样保留。
    #[test]
    fn title_placeholder_translates_prefix_and_keeps_suffix() {
        assert_eq!(
            translate_title(Lang::ZhTw, "未命名对话 · a1b2c3"),
            "未命名對話 · a1b2c3"
        );
        assert_eq!(
            translate_title(Lang::En, "未命名对话 · a1b2c3"),
            "Unnamed conversation · a1b2c3"
        );
        assert_eq!(
            translate_title(Lang::Ja, "未命名对话 · a1b2c3"),
            "無題の会話 · a1b2c3"
        );
        assert_eq!(
            translate_title(Lang::Es, "未命名对话 · a1b2c3"),
            "Conversación sin título · a1b2c3"
        );
        assert_eq!(
            translate_title(Lang::ZhCn, "未命名对话 · a1b2c3"),
            "未命名对话 · a1b2c3"
        );
        assert_eq!(translate_title(Lang::En, "重构登录模块"), "重构登录模块");
    }

    /// 工具确认五语拼句：命令做参数、理由括注，与映射层简中句式一一对应。
    #[test]
    fn tool_confirm_sentence_composes_in_five_languages() {
        let confirm = ToolConfirm {
            tool: Some("Bash".into()),
            params: vec!["cargo test".into()],
            reason: Some("跑测试".into()),
        };
        assert_eq!(
            tool_confirm_sentence(&confirm, Lang::ZhCn).unwrap(),
            "工具 Bash 请求确认：cargo test（跑测试）"
        );
        assert_eq!(
            tool_confirm_sentence(&confirm, Lang::ZhTw).unwrap(),
            "工具 Bash 請求確認：cargo test（跑测试）",
            "理由是外部原文，繁中句式只换连接词，原文原样拼入"
        );
        assert_eq!(
            tool_confirm_sentence(&confirm, Lang::En).unwrap(),
            "Tool Bash needs your confirmation: cargo test (跑测试)"
        );
        assert_eq!(
            tool_confirm_sentence(&confirm, Lang::Ja).unwrap(),
            "ツール Bash の確認が必要です：cargo test（跑测试）"
        );
        assert_eq!(
            tool_confirm_sentence(&confirm, Lang::Es).unwrap(),
            "La herramienta Bash necesita tu confirmación: cargo test (跑测试)"
        );
        let bare = ToolConfirm {
            tool: Some("Edit".into()),
            ..ToolConfirm::default()
        };
        assert_eq!(
            tool_confirm_sentence(&bare, Lang::ZhCn).unwrap(),
            "工具 Edit 请求确认"
        );
        assert_eq!(
            tool_confirm_sentence(&bare, Lang::En).unwrap(),
            "Tool Edit needs your confirmation"
        );
        let dup = ToolConfirm {
            tool: Some("Bash".into()),
            params: vec!["跑测试".into()],
            reason: Some("跑测试".into()),
        };
        assert_eq!(
            tool_confirm_sentence(&dup, Lang::ZhCn).unwrap(),
            "工具 Bash 请求确认：跑测试"
        );
    }

    /// 空结构回 None；有参数没工具名时兜住可读性；说明文案带结构按语言重拼、
    /// 无结构保底原样。
    #[test]
    fn localize_message_falls_back_to_original() {
        let empty = ToolConfirm::default();
        assert_eq!(tool_confirm_sentence(&empty, Lang::En), None);
        let no_tool = ToolConfirm {
            params: vec!["ls".into()],
            ..ToolConfirm::default()
        };
        assert_eq!(
            tool_confirm_sentence(&no_tool, Lang::ZhCn).unwrap(),
            "某个工具请求确认：ls"
        );
        assert_eq!(
            tool_confirm_sentence(&no_tool, Lang::En).unwrap(),
            "A tool needs your confirmation: ls"
        );
        assert_eq!(
            translate_title(Lang::En, "未命名对话的排查方案"),
            "未命名对话的排查方案"
        );
        assert_eq!(
            t2(Key::QuotaRemaining, Lang::En, "{1}", "10"),
            "{1}: about 10% left"
        );
        assert_eq!(
            localize_message(Lang::En, "工具 Bash 请求确认", None),
            "工具 Bash 请求确认"
        );
        let confirm = ToolConfirm {
            tool: Some("Bash".into()),
            params: vec!["cargo test".into()],
            reason: None,
        };
        assert_eq!(
            localize_message(Lang::En, "工具 Bash 请求确认：cargo test", Some(&confirm)),
            "Tool Bash needs your confirmation: cargo test"
        );
    }

    /// ToolConfirm 的序列化形态：空字段全部省略，老事件流不带这个字段也能解析。
    #[test]
    fn tool_confirm_serializes_compactly() {
        let confirm = ToolConfirm {
            tool: Some("Bash".into()),
            params: vec![],
            reason: None,
        };
        let text = serde_json::to_string(&confirm).unwrap();
        assert_eq!(text, r#"{"tool":"Bash"}"#);
        assert_eq!(serde_json::from_str::<ToolConfirm>(&text).unwrap(), confirm);
        let parsed: ToolConfirm = serde_json::from_str("{}").unwrap();
        assert!(parsed.is_empty());
    }
}
