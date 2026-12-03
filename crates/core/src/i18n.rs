//! 三语底层（第 2 波多语言骨架）：界面语言档、系统语言映射的纯函数、
//! 以及一份轻量静态三语词典（简体中文 / 地道繁体中文 / 自然英文）。
//!
//! 设计取舍：
//! - 不引第三方翻译库：桌面端文案是有限集合，静态词典查表即得，无运行期开销；
//! - 词条以简体中文为基准语：磁盘留底与旧数据里存的中文原文，靠
//!   [`translate_event_label`] / [`translate_agent_name`] / [`translate_project`]
//!   等按当前语言现场翻译；真实项目目录名与助手发来的原文绝不机翻；
//! - 繁体中文按台湾常用界面用语翻译（設定／通知／確認／儲存／資料夾／檔案），
//!   不做简繁字符机械转换。

use serde::{Deserialize, Serialize};

/// 界面实际生效的语言（三语）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lang {
    /// 简体中文（基准语，与改动前文案逐字一致）。
    ZhCn,
    /// 繁体中文（台湾常用界面用语）。
    ZhTw,
    /// 英文。
    En,
}

impl Lang {
    /// 传给网页窗口的语言代号（window.agentbellLang 的取值）。
    pub fn code(self) -> &'static str {
        match self {
            Self::ZhCn => "zh_cn",
            Lang::ZhTw => "zh_tw",
            Lang::En => "en",
        }
    }

    /// 从窗口语言代号还原档位：认不出的值回简中（基准语，现状行为）。
    pub fn from_code(code: &str) -> Self {
        match code {
            "zh_tw" => Self::ZhTw,
            "en" => Self::En,
            _ => Self::ZhCn,
        }
    }

    /// 全部档位（供设置页枚举与自动检查遍历）。
    pub fn all() -> [Lang; 3] {
        [Self::ZhCn, Self::ZhTw, Self::En]
    }
}

// ---------------- 系统显示语言映射（纯函数，自动检查覆盖） ----------------

/// Windows 语言 ID（LANGID）→ 界面语言：繁体中文子语言（台湾 0x0404、香港
/// 0x0C04、澳门 0x1404、繁体通用 0x7C04 等）映射繁中；其余中文子语言（大陆
/// 0x0804、新加坡 0x1004 等，含未知新增值）映射简中；非中文映射英文。
/// 判定按「已知繁中子语言白名单、其余中文一律简中」进行，与拍板口径及
/// [`lang_from_env_value`] 同向：繁中地区白名单认得出就归繁中，
/// 认不出的中文子语言宁可落简中（基准语，现状行为），不自行扩权。
pub fn lang_from_langid(raw: u16) -> Lang {
    let primary = raw & 0x03ff;
    if primary != 0x04 {
        // 主语言不是中文（0x04）→ 英文。
        return Lang::En;
    }
    let sublang = raw >> 10;
    match sublang {
        // 台湾（0x01）/ 香港（0x03）/ 澳门（0x05）/ 繁体通用（0x1F）→ 繁中。
        0x01 | 0x03 | 0x05 | 0x1F => Lang::ZhTw,
        // 其余中文子语言（大陆 0x02、新加坡 0x04、未知新增值）→ 简中。
        _ => Lang::ZhCn,
    }
}

/// 类 Unix 环境变量值（LC_ALL / LC_MESSAGES / LANG，如 "zh_CN.UTF-8"、
/// "zh_TW"、"en_US"）→ 界面语言：编码后缀（点号之后）剥掉再比；zh_Hant /
/// zh_TW / zh_HK / zh_MO → 繁中，其余 zh → 简中，非中文（含 "C" 与 "POSIX"）
/// → 英文。空值按英文兜底（调用方按 LC_ALL → LC_MESSAGES → LANG 顺序取值）。
pub fn lang_from_env_value(value: &str) -> Lang {
    let base = value.split('.').next().unwrap_or("").trim().to_lowercase();
    match base.as_str() {
        "zh_tw" | "zh_hant" | "zh_hk" | "zh_mo" | "zh_hant_tw" | "zh_hant_hk" => Lang::ZhTw,
        _ if base.starts_with("zh") => Lang::ZhCn,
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
    // ---- 常驻小窗标题（全屏遮罩 / 悬浮胶囊 / 边缘光晕；无边框窗不显示标题栏，
    //      但窗口管理器、辅助工具与调试器读得到，按语言换着写更整洁） ----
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
    // ---- 语音播报话术（与 core::event::event_speech 的简中值一一对应，
    //      第 2 波三语；念出来要自然成句） ----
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
    // ---- 设置页「试念」示例句（第 4 波：试念按当前生效语言出句） ----
    VoicePreview,
}

/// 取一条词条的三个语言版本：(简中, 繁中, 英文)。简中列保持与改动前逐字一致。
const fn entry(key: Key) -> (&'static str, &'static str, &'static str) {
    match key {
        // ---- 托盘右键菜单 ----
        Key::TrayTest => ("发送测试提醒", "傳送測試提醒", "Send a test reminder"),
        Key::TrayShowLast => ("显示最后一条", "顯示最後一筆", "Show last reminder"),
        Key::TrayPendingList => ("待处理列表", "待處理清單", "Pending reminders"),
        Key::TrayHistory => ("历史提醒", "歷史提醒", "Reminder history"),
        Key::TrayMute => ("静音", "靜音", "Mute"),
        Key::TrayMute30 => ("静音 30 分钟", "靜音 30 分鐘", "Mute for 30 minutes"),
        Key::TrayMute60 => ("静音 1 小时", "靜音 1 小時", "Mute for 1 hour"),
        Key::TrayMute180 => ("静音 3 小时", "靜音 3 小時", "Mute for 3 hours"),
        Key::TrayPauseResume => (
            "暂停/恢复（不限时）",
            "暫停／恢復（不限時）",
            "Pause / Resume (no time limit)",
        ),
        Key::TrayUnmute => ("取消静音", "取消靜音", "Unmute"),
        Key::TrayMeeting => ("会议模式", "會議模式", "Meeting mode"),
        Key::TrayMeeting30 => (
            "会议模式 · 本次 30 分钟",
            "會議模式 · 本次 30 分鐘",
            "Meeting mode · 30 minutes",
        ),
        Key::TrayMeeting60 => (
            "会议模式 · 本次 1 小时",
            "會議模式 · 本次 1 小時",
            "Meeting mode · 1 hour",
        ),
        Key::TrayMeeting120 => (
            "会议模式 · 本次 2 小时",
            "會議模式 · 本次 2 小時",
            "Meeting mode · 2 hours",
        ),
        Key::TrayMeetingOff => ("关闭会议模式", "關閉會議模式", "Turn off meeting mode"),
        Key::TrayMainUi => ("主界面", "主畫面", "Main window"),
        Key::TrayQuit => ("退出 AgentBell", "結束 AgentBell", "Quit AgentBell"),
        // ---- 常驻小窗标题 ----
        Key::MaskWindowTitle => (
            "AgentBell 全屏提醒",
            "AgentBell 全螢幕提醒",
            "AgentBell fullscreen reminder",
        ),
        Key::CapsuleWindowTitle => (
            "AgentBell 悬浮胶囊",
            "AgentBell 懸浮膠囊",
            "AgentBell floating capsule",
        ),
        Key::GlowWindowTitle => (
            "AgentBell 边缘光晕",
            "AgentBell 邊緣光暈",
            "AgentBell edge glow",
        ),
        // ---- 配额用量告警与重置 ----
        Key::QuotaWindowWeekly => ("每周额度", "每週額度", "Weekly quota"),
        Key::QuotaWindowDaily => ("每日额度", "每日額度", "Daily quota"),
        Key::QuotaWindowHours => ("{} 小时额度", "{} 小時額度", "{}-hour quota"),
        Key::QuotaTierBelow => ("不足 {}%", "不足 {}%", " below {}%"),
        Key::QuotaRemaining => ("{0}剩余约 {1}%", "{0}剩餘約 {1}%", "{0}: about {1}% left"),
        Key::QuotaResetSuffix => ("后重置", "後重置", "until reset"),
        Key::QuotaWindowResetNoData => (
            "（窗口已重置，等待新数据）",
            "（視窗已重置，等待新資料）",
            " (window has reset, waiting for fresh data)",
        ),
        Key::QuotaDataSource => (
            "。数据取自 {} 写在本机的会话记录，仅供参考。",
            "。資料取自 {} 寫在本機的對話紀錄，僅供參考。",
            ". Figures come from {} session logs on this machine, for reference only.",
        ),
        Key::QuotaResetDoneTitle => ("{}已重置", "{}已重置", "{} has been reset"),
        Key::QuotaResetDoneMsg => (
            "{0}已重置回满，可以继续使用了。数据取自 {1} 写在本机的会话记录，仅供参考。",
            "{0}已重置回滿，可以繼續使用了。資料取自 {1} 寫在本機的對話紀錄，僅供參考。",
            "{0} has been refilled and ready to use. Figures come from {1} session logs on this machine, for reference only.",
        ),
        // ---- 倒计时与重置时刻 ----
        Key::CountdownPastReset => ("已过重置时刻", "已過重置時刻", "past reset time"),
        Key::CountdownUnder30Min => ("不足 30 分钟", "不足 30 分鐘", "less than 30 minutes"),
        Key::CountdownAbout30Min => ("约 30 分钟", "約 30 分鐘", "about 30 minutes"),
        Key::CountdownAboutHours => ("约 {} 小时", "約 {} 小時", "about {} hours"),
        // ---- 测试提醒 ----
        Key::TestTitle => (
            "测试提醒：链路正常",
            "測試提醒：鏈路正常",
            "Test reminder: pipeline OK",
        ),
        Key::TestMessage => (
            "如果你看到了这张卡片并听到了语音，说明提醒链路正常。",
            "如果你看到這張卡片並聽到語音，表示提醒鏈路正常。",
            "If you can see this card and hear the voice, the reminder pipeline is working.",
        ),
        Key::TestSpeech => (
            "AgentBell 测试提醒，链路正常",
            "AgentBell 測試提醒，鏈路正常",
            "AgentBell test reminder, pipeline working",
        ),
        // ---- 主界面：额度空态与跳回报错 ----
        Key::QuotaNoSnapshot => (
            "最近的 Codex 会话文件里还没有可用的额度快照（可能久未使用或用 API Key 登录）",
            "最近的 Codex 對話檔案裡還沒有可用的額度快照（可能很久沒用，或用 API Key 登入）",
            "No usable quota snapshot in recent Codex session files (idle for a while, or signed in with an API key)",
        ),
        Key::QuotaNoCodex => (
            "本机没有安装 Codex，没有额度数据可看",
            "本機沒有安裝 Codex，沒有額度資料可看",
            "Codex is not installed on this machine, so there is no quota data",
        ),
        Key::JumpNoId => (
            "没有指定要跳回的提醒编号",
            "沒有指定要跳回的提醒編號",
            "No reminder number given to jump back to",
        ),
        Key::JumpNotFound => (
            "没找到这条提醒，或它的落点打不开",
            "找不到這筆提醒，或它的落點打不開",
            "Reminder not found, or its target could not be opened",
        ),
        Key::JumpHistoryNotFound => (
            "历史里没找到这条记录，或它的落点打不开",
            "歷史裡找不到這筆紀錄，或它的落點打不開",
            "Entry not found in history, or its target could not be opened",
        ),
        // ---- 音频校验报错（sound.rs 9 处 + 非平台提示） ----
        Key::SndOnlyWavMp3 => ("只支持 WAV 或 MP3 音频", "只支援 WAV 或 MP3 音訊", "Only WAV or MP3 audio is supported"),
        Key::SndCannotRead => ("读不到这个文件", "讀不到這個檔案", "Cannot read this file"),
        Key::SndNotFile => ("这不是一个文件", "這不是一個檔案", "This is not a file"),
        Key::SndEmptyFile => ("这个文件是空的", "這個檔案是空的", "This file is empty"),
        Key::SndTooLarge => (
            "文件超过 10 MB（{} MB），换一段短一点的音效吧",
            "檔案超過 10 MB（{} MB），換一段短一點的音效吧",
            "The file is over 10 MB ({} MB); pick a shorter sound clip",
        ),
        Key::SndWavBroken => (
            "这个 WAV 文件内容不完整或已损坏",
            "這個 WAV 檔案內容不完整或已損壞",
            "This WAV file is incomplete or corrupted",
        ),
        Key::SndMkdirFailed => ("创建目录失败：{}", "建立資料夾失敗：{}", "Failed to create folder: {}"),
        Key::SndBadName => ("文件名不可用", "檔名不可用", "File name is not usable"),
        Key::SndCopyFailed => ("复制音频失败：{}", "複製音訊失敗：{}", "Failed to copy the audio: {}"),
        Key::SndPickUnsupported => (
            "当前平台暂不支持在设置页选择本地音频",
            "目前平台暫不支援在設定頁選擇本機音訊",
            "Choosing a local audio file is not supported on this platform",
        ),
        // ---- 系统文件选择框 ----
        Key::FilterJson => ("JSON 文件", "JSON 檔案", "JSON files"),
        Key::FilterCsv => ("CSV 文件", "CSV 檔案", "CSV files"),
        Key::FilterAudio => ("音频文件", "音訊檔案", "Audio files"),
        Key::DlgOpenGenericFailed => ("打不开文件对话框：{}", "打不開檔案對話框：{}", "Cannot open the file dialog: {}"),
        Key::DlgSaveFailed => ("打不开保存文件框：{}", "打不開儲存檔案對話框：{}", "Cannot open the save dialog: {}"),
        Key::DlgPickFailed => ("打不开选择文件框：{}", "打不開選擇檔案對話框：{}", "Cannot open the pick dialog: {}"),
        Key::DlgSaveShowError => ("保存文件框出错：{}", "儲存檔案對話框出錯：{}", "Save dialog error: {}"),
        Key::DlgPickShowError => ("选择文件框出错：{}", "選擇檔案對話框出錯：{}", "Pick dialog error: {}"),
        Key::DlgCrashed => ("文件对话框异常退出：{}", "檔案對話框異常結束：{}", "File dialog exited unexpectedly: {}"),
        Key::DlgPickCrashed => ("文件选择框异常退出：{}", "檔案選擇框異常結束：{}", "File picker exited unexpectedly: {}"),
        Key::DlgSaveGetResultFailed => ("取保存位置失败：{}", "取得儲存位置失敗：{}", "Failed to get the save location: {}"),
        Key::DlgGetFileFailed => ("取文件失败：{}", "取得檔案失敗：{}", "Failed to get the file: {}"),
        Key::DlgGetPathFailed => ("取路径失败：{}", "取得路徑失敗：{}", "Failed to get the path: {}"),
        Key::DlgPathNotUnicode => ("路径不是有效的 Unicode", "路徑不是有效的 Unicode", "The path is not valid Unicode"),
        Key::DlgUnsupportedPlatform => (
            "当前平台暂不支持文件选择框，见 docs/cross-platform-plan.md",
            "目前平台暫不支援檔案選擇框，見 docs/cross-platform-plan.md",
            "The file dialog is not supported on this platform, see docs/cross-platform-plan.md",
        ),
        Key::DlgTitleExportSettings => ("导出设置", "匯出設定", "Export settings"),
        Key::DlgTitleImportSettings => ("导入设置", "匯入設定", "Import settings"),
        Key::DlgTitleExportHistoryCsv => (
            "导出历史记录（表格 CSV）",
            "匯出歷史紀錄（表格 CSV）",
            "Export reminder history (spreadsheet CSV)",
        ),
        Key::DlgTitleExportHistoryJson => (
            "导出历史记录（原始 JSON）",
            "匯出歷史紀錄（原始 JSON）",
            "Export reminder history (raw JSON)",
        ),
        Key::DlgTitlePickSound => ("选择提示音", "選擇提示音", "Choose an alert sound"),
        Key::DlgOkUseSound => ("使用这个音频", "使用這個音效", "Use this audio"),
        // ---- 设置导入 / 导出 / 保存报错 ----
        Key::ImportNotJson => ("这个文件不是有效的 JSON：{}", "這個檔案不是有效的 JSON：{}", "This file is not valid JSON: {}"),
        Key::ImportNotSettings => (
            "这个文件不是 AgentBell 的设置：内容不是一份配置对象",
            "這個檔案不是 AgentBell 的設定：內容不是一份設定物件",
            "This file is not AgentBell settings: the content is not a settings object",
        ),
        Key::ImportNoKnownKeys => (
            "这个文件不是 AgentBell 的设置：里面没有认出任何一项本程序的配置",
            "這個檔案不是 AgentBell 的設定：裡面沒有認出任何一項本程式的設定",
            "This file is not AgentBell settings: none of this app's settings were recognized",
        ),
        Key::ImportInvalidValue => ("文件内容不是 AgentBell 的设置：{}", "檔案內容不是 AgentBell 的設定：{}", "The file content is not AgentBell settings: {}"),
        Key::ImportReadFailed => ("读不了这个文件：{}", "讀不了這個檔案：{}", "Cannot read this file: {}"),
        Key::ExportTidyFailed => ("整理设置失败：{}", "整理設定失敗：{}", "Failed to serialize settings: {}"),
        Key::ExportBoxError => ("保存文件框异常：{}", "儲存檔案對話框異常：{}", "Save dialog error: {}"),
        Key::ExportRunError => ("导出异常：{}", "匯出異常：{}", "Export failed: {}"),
        Key::PickBoxError => ("文件选择框异常：{}", "檔案選擇框異常：{}", "File picker error: {}"),
        Key::WriteFailed => ("写入文件失败：{}", "寫入檔案失敗：{}", "Failed to write the file: {}"),
        Key::CsvNoHistory => ("还没有可导出的历史记录", "還沒有可匯出的歷史紀錄", "No reminder history to export yet"),
        Key::AutostartFailed => ("开机自动启动设置失败：{}", "開機自動啟動設定失敗：{}", "Failed to set launch at startup: {}"),
        Key::AutostartBackendMissing => ("找不到后台程序文件", "找不到背景程式檔案", "The background executable was not found"),
        Key::AutostartUnsupported => (
            "当前平台暂不支持在设置页开关机自启，见 docs/cross-platform-plan.md",
            "目前平台暫不支援在設定頁開關開機啟動，見 docs/cross-platform-plan.md",
            "Toggling launch at startup is not supported on this platform, see docs/cross-platform-plan.md",
        ),
        // ---- CSV 导出表头 ----
        Key::CsvTime => ("发生时间", "發生時間", "Occurred at"),
        Key::CsvAgent => ("助手", "助理", "Agent"),
        Key::CsvType => ("类型", "類型", "Type"),
        Key::CsvTitle => ("标题", "標題", "Title"),
        Key::CsvProject => ("项目", "專案", "Project"),
        Key::CsvMessage => ("说明", "說明", "Message"),
        Key::CsvDuplicates => ("重复次数", "重複次數", "Duplicates"),
        Key::CsvWorkingDir => ("工作目录", "工作資料夾", "Working directory"),
        // ---- 占位词（旧数据现场翻译；留底仍存简中原词） ----
        Key::PlaceholderLocal => ("本机", "本機", "This device"),
        Key::PlaceholderUnnamedProject => ("未命名项目", "未命名專案", "Unnamed project"),
        Key::PlaceholderHidden => ("已隐藏", "已隱藏", "Hidden"),
        Key::PlaceholderUnnamedConversation => ("未命名对话", "未命名對話", "Unnamed conversation"),
        Key::AgentGeneric => ("通用", "一般", "Generic"),
        Key::AgentFallback => ("智能体", "智慧型助理", "Assistant"),
        // ---- 事件标签 ----
        Key::EventCompleted => ("已完成", "已完成", "Completed"),
        Key::EventNeedsInput => ("待处理", "待處理", "Needs input"),
        Key::EventError => ("异常", "異常", "Error"),
        Key::EventUsage => ("用量告警", "用量警報", "Usage alert"),
        Key::EventNotify => ("提醒", "提醒", "Notice"),
        // ---- 语音播报话术（简中与 event_speech 逐字一致；念出来要自然成句） ----
        Key::SpeechCompleted => ("已完成", "已完成", "has finished"),
        Key::SpeechNeedsInput => ("需要你确认", "需要你確認", "needs your input"),
        Key::SpeechError => ("执行出错", "執行出錯", "hit an error"),
        Key::SpeechUsage => ("配额快用完了", "額度快用完了", "is running low on quota"),
        Key::SpeechGeneric => ("发来一条提醒", "發來一條提醒", "sent a reminder"),
        // 播报句式模板：{0}=助手名、{1}=事件话术、{2}=对话标题、{3}=项目名。
        Key::SpeechFmtStandard => (
            "{0} {1}，对话《{2}》",
            "{0} {1}，對話《{2}》",
            "{0} {1} in conversation \"{2}\"",
        ),
        Key::SpeechFmtWithProject => (
            "{0} 在 {3} {1}，对话《{2}》",
            "{0} 在 {3} {1}，對話《{2}》",
            "{0} {1} in {3}, conversation \"{2}\"",
        ),
        Key::SpeechDetailsConfirm => ("要确认的是", "要確認的是", "details"),
        Key::SpeechDetailsReason => ("原因是", "原因是", "reason"),
        // ---- 工具确认拼句 ----
        Key::ToolConfirmHead => (
            "工具 {} 请求确认",
            "工具 {} 請求確認",
            "Tool {} needs your confirmation",
        ),
        // ---- 设置页「试念」示例句（第 4 波） ----
        Key::VoicePreview => (
            "AgentBell 语音试念，这是一句示例。",
            "AgentBell 語音試念，這是一句示例。",
            "AgentBell voice preview, this is a sample sentence.",
        ),
    }
}

/// 取词条：按语言返回那一句。简中列与改动前文案逐字一致。
pub fn t(key: Key, lang: Lang) -> &'static str {
    let (zh_cn, zh_tw, en) = entry(key);
    match lang {
        Lang::ZhCn => zh_cn,
        Lang::ZhTw => zh_tw,
        Lang::En => en,
    }
}

/// 带一个占位值的词条组装（词内 "{}" 换成传入值）。
pub fn t1(key: Key, lang: Lang, value: &str) -> String {
    t(key, lang).replace("{}", value)
}

/// 带两个占位值的词条组装（词内 "{0}" 换第一个值、"{1}" 换第二个值）。
pub fn t2(key: Key, lang: Lang, first: &str, second: &str) -> String {
    t(key, lang)
        .replace("{0}", first)
        .replace("{1}", second)
}

// ---------------- 显示名与占位词的现场翻译 ----------------

/// 提醒类型标签：事件类型（completed / needs_input / error / usage / 其他）
/// 按当前语言出标签。与 [`event_label`]（简中静态版）同一套取值口径。
pub fn event_label_for(event: &str, lang: Lang) -> &'static str {
    match event {
        "completed" => t(Key::EventCompleted, lang),
        "needs_input" => t(Key::EventNeedsInput, lang),
        "error" => t(Key::EventError, lang),
        "usage" => t(Key::EventUsage, lang),
        _ => t(Key::EventNotify, lang),
    }
}

/// 提醒类型的语音话术（第 2 波三语）：事件类型按当前语言出「念出来」的
/// 那一句（如 completed 念「已完成 / 已完成 / has finished」）。与
/// crate::event::event_speech（简中静态版）同一套取值口径，简中逐字一致。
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

/// 按留底里的简中占位标题现场翻译：「未命名对话 · 短号」整串按语言重拼；
/// 其余标题（真实对话标题、项目名、外部原文）原样返回。
pub fn translate_title(lang: Lang, title: &str) -> String {
    if let Some(rest) = title.strip_prefix("未命名对话") {
        // 后缀形如「 · a1b2c3d4」：保留短号原样，只换前缀。
        return format!("{}{}", t(Key::PlaceholderUnnamedConversation, lang), rest);
    }
    title.to_string()
}

// ---------------- 工具确认句式的三语现场拼装 ----------------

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
/// 拼法与映射层简中现状句式完全对应：
/// - 只有工具名：「工具 X 请求确认」；
/// - 带参数：「工具 X 请求确认：p1，p2」；
/// - 理由与参数不同文时在末尾括注「（理由）」（截 60 字，与映射层一致）；
/// - 结构为空返回 None，调用方保底显示原 message。
pub fn tool_confirm_sentence(
    confirm: &ToolConfirm,
    lang: Lang,
) -> Option<String> {
    if confirm.is_empty() {
        return None;
    }
    let mut message = match &confirm.tool {
        Some(tool) => t1(Key::ToolConfirmHead, lang, tool),
        // 没有工具名时按现状口径退回占位头（映射层同样在无工具名时留空 message，
        // 这里只在「有参数/理由、无工具名」的罕见组合里兜住可读性）。
        None => match lang {
            Lang::En => "A tool".to_string(),
            Lang::ZhTw => "某個工具".to_string(),
            Lang::ZhCn => "某个工具".to_string(),
        },
    };
    if !confirm.params.is_empty() {
        let joined = confirm.params.join(match lang {
            Lang::En => ", ",
            _ => "，",
        });
        message.push_str(match lang {
            Lang::En => ": ",
            _ => "：",
        });
        message.push_str(&joined);
    }
    if let Some(reason) = confirm.reason.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if !confirm.params.iter().any(|p| p == reason) {
            let reason = crate::util::truncate(reason, 60);
            message.push_str(&format!(
                "{}{}{}",
                match lang {
                    Lang::En => " (",
                    _ => "（",
                },
                reason,
                match lang {
                    Lang::En => ")",
                    _ => "）",
                }
            ));
        }
    }
    Some(message)
}

/// 展示用的说明文案（纯逻辑）：带工具确认结构且结构非空时按当前语言现场
/// 重拼（参数与理由是外部原文，原样拼入）；没有结构（旧数据）或结构为空时
/// 原样返回留底里的 message——外部原文绝不机翻。
pub fn localize_message(
    lang: Lang,
    message: &str,
    confirm: Option<&ToolConfirm>,
) -> String {
    match confirm {
        Some(c) if !c.is_empty() => tool_confirm_sentence(c, lang)
            .unwrap_or_else(|| message.to_string()),
        _ => message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 语言代号往返：三档各自的代号能原样还原，认不出的回简中。
    #[test]
    fn lang_code_roundtrip() {
        assert_eq!(Lang::from_code(Lang::ZhCn.code()), Lang::ZhCn);
        assert_eq!(Lang::from_code(Lang::ZhTw.code()), Lang::ZhTw);
        assert_eq!(Lang::from_code(Lang::En.code()), Lang::En);
        assert_eq!(Lang::from_code("fr"), Lang::ZhCn, "认不出的代号回基准语");
        assert_eq!(Lang::from_code(""), Lang::ZhCn);
    }

    /// Windows 语言 ID 映射：繁中四种子语言与简中子语言各归各位，非中文归英文。
    #[test]
    fn langid_maps_to_right_chinese_variant() {
        assert_eq!(lang_from_langid(0x0404), Lang::ZhTw, "zh-TW");
        assert_eq!(lang_from_langid(0x0C04), Lang::ZhTw, "zh-HK");
        assert_eq!(lang_from_langid(0x1404), Lang::ZhTw, "zh-MO");
        assert_eq!(lang_from_langid(0x7C04), Lang::ZhTw, "zh-Hant 通用");
        assert_eq!(lang_from_langid(0x0804), Lang::ZhCn, "zh-CN");
        assert_eq!(lang_from_langid(0x1004), Lang::ZhCn, "zh-SG");
        assert_eq!(lang_from_langid(0x0409), Lang::En, "en-US");
        assert_eq!(lang_from_langid(0x0411), Lang::En, "ja-JP");
        // 拍板口径：繁中子语言走白名单，认不出的中文子语言一律回简中
        // （基准语）——未知新增值绝不自行扩权归繁中。
        // LANGID 布局：低 10 位主语言、高 6 位子语言，未知子语言用
        // (S << 10) | 0x04 构造。
        assert_eq!(lang_from_langid(0x1804), Lang::ZhCn, "未知中文子语言 0x06 → 简中");
        assert_eq!(lang_from_langid(0xA004), Lang::ZhCn, "未知中文子语言 0x28 → 简中");
        assert_eq!(lang_from_langid(0x4804), Lang::ZhCn, "子语言 0x12 不在繁中白名单");
    }

    /// 类 Unix 环境变量值映射：编码后缀剥掉再比，繁中写法与简中写法分开。
    #[test]
    fn env_value_maps_to_right_language() {
        assert_eq!(lang_from_env_value("zh_CN.UTF-8"), Lang::ZhCn);
        assert_eq!(lang_from_env_value("zh_SG"), Lang::ZhCn);
        assert_eq!(lang_from_env_value("zh_TW"), Lang::ZhTw);
        assert_eq!(lang_from_env_value("zh_TW.UTF-8"), Lang::ZhTw);
        assert_eq!(lang_from_env_value("zh_HK"), Lang::ZhTw);
        assert_eq!(lang_from_env_value("zh_Hant"), Lang::ZhTw);
        assert_eq!(lang_from_env_value("en_US.UTF-8"), Lang::En);
        assert_eq!(lang_from_env_value("C"), Lang::En);
        assert_eq!(lang_from_env_value("POSIX"), Lang::En);
        assert_eq!(lang_from_env_value(""), Lang::En);
    }

    /// 词典三语齐全：每个词条三个语言版本都非空且互不完全相同。
    #[test]
    fn every_entry_has_all_three_languages() {
        let keys = [
            Key::TrayTest, Key::TrayShowLast, Key::TrayPendingList, Key::TrayHistory,
            Key::TrayMute, Key::TrayMute30, Key::TrayMute60, Key::TrayMute180,
            Key::TrayPauseResume, Key::TrayUnmute, Key::TrayMeeting, Key::TrayMeeting30,
            Key::TrayMeeting60, Key::TrayMeeting120, Key::TrayMeetingOff, Key::TrayMainUi,
            Key::TrayQuit, Key::MaskWindowTitle, Key::CapsuleWindowTitle, Key::GlowWindowTitle,
            Key::QuotaWindowWeekly, Key::QuotaWindowDaily,
            Key::QuotaWindowHours,
            Key::QuotaTierBelow, Key::QuotaRemaining, Key::QuotaResetSuffix,
            Key::QuotaWindowResetNoData, Key::QuotaDataSource, Key::QuotaResetDoneTitle,
            Key::QuotaResetDoneMsg, Key::CountdownPastReset, Key::CountdownUnder30Min,
            Key::CountdownAbout30Min, Key::CountdownAboutHours, Key::TestTitle, Key::TestMessage,
            Key::TestSpeech, Key::QuotaNoSnapshot, Key::QuotaNoCodex, Key::JumpNoId,
            Key::JumpNotFound, Key::JumpHistoryNotFound, Key::SndOnlyWavMp3, Key::SndCannotRead,
            Key::SndNotFile, Key::SndEmptyFile, Key::SndTooLarge, Key::SndWavBroken,
            Key::SndMkdirFailed, Key::SndBadName, Key::SndCopyFailed, Key::SndPickUnsupported,
            Key::FilterJson, Key::FilterCsv, Key::FilterAudio, Key::DlgOpenGenericFailed,
            Key::DlgSaveFailed, Key::DlgPickFailed, Key::DlgSaveShowError, Key::DlgPickShowError,
            Key::DlgCrashed, Key::DlgPickCrashed, Key::DlgSaveGetResultFailed,
            Key::DlgGetFileFailed, Key::DlgGetPathFailed, Key::DlgPathNotUnicode,
            Key::DlgUnsupportedPlatform, Key::DlgTitleExportSettings, Key::DlgTitleImportSettings,
            Key::DlgTitleExportHistoryCsv, Key::DlgTitleExportHistoryJson, Key::DlgTitlePickSound,
            Key::DlgOkUseSound, Key::ImportNotJson, Key::ImportNotSettings, Key::ImportNoKnownKeys,
            Key::ImportInvalidValue, Key::ImportReadFailed, Key::ExportTidyFailed,
            Key::ExportBoxError, Key::ExportRunError, Key::PickBoxError, Key::WriteFailed,
            Key::CsvNoHistory, Key::AutostartFailed, Key::AutostartBackendMissing,
            Key::AutostartUnsupported, Key::CsvTime, Key::CsvAgent, Key::CsvType, Key::CsvTitle,
            Key::CsvProject, Key::CsvMessage, Key::CsvDuplicates, Key::CsvWorkingDir,
            Key::PlaceholderLocal, Key::PlaceholderUnnamedProject, Key::PlaceholderHidden,
            Key::PlaceholderUnnamedConversation, Key::AgentGeneric, Key::AgentFallback,
            Key::EventCompleted, Key::EventNeedsInput, Key::EventError, Key::EventUsage,
            Key::EventNotify, Key::SpeechCompleted, Key::SpeechNeedsInput, Key::SpeechError,
            Key::SpeechUsage, Key::SpeechGeneric, Key::SpeechFmtStandard,
            Key::SpeechFmtWithProject, Key::SpeechDetailsConfirm, Key::SpeechDetailsReason,
            Key::ToolConfirmHead, Key::VoicePreview,
        ];
        for key in keys {
            let (zh_cn, zh_tw, en) = entry(key);
            assert!(!zh_cn.is_empty(), "{key:?} 简中缺失");
            assert!(!zh_tw.is_empty(), "{key:?} 繁中缺失");
            assert!(!en.is_empty(), "{key:?} 英文缺失");
        }
    }

    /// 托盘词条三语抽查：简中与改动前逐字一致，繁中按台湾用语，英文自然成句。
    #[test]
    fn tray_entries_read_natively_in_all_three() {
        for lang in Lang::all() {
            assert_eq!(t(Key::TrayTest, lang), match lang {
                Lang::ZhCn => "发送测试提醒",
                Lang::ZhTw => "傳送測試提醒",
                Lang::En => "Send a test reminder",
            });
            assert_eq!(t(Key::TrayPendingList, lang), match lang {
                Lang::ZhCn => "待处理列表",
                Lang::ZhTw => "待處理清單",
                Lang::En => "Pending reminders",
            });
            assert_eq!(t(Key::TrayQuit, lang), match lang {
                Lang::ZhCn => "退出 AgentBell",
                Lang::ZhTw => "結束 AgentBell",
                Lang::En => "Quit AgentBell",
            });
        }
        // 繁中必须是地道用词：設定／儲存／檔案这类台湾界面用语，
        // 不得出现简体字形或简繁混排。
        assert_eq!(t(Key::DlgTitleExportSettings, Lang::ZhTw), "匯出設定");
        assert_eq!(t(Key::DlgTitleImportSettings, Lang::ZhTw), "匯入設定");
        assert_eq!(t(Key::WriteFailed, Lang::ZhTw), "寫入檔案失敗：{}");
        assert_eq!(t(Key::SndOnlyWavMp3, Lang::ZhTw), "只支援 WAV 或 MP3 音訊");
    }

    /// 音频校验与导入导出报错三语：简中保留原句，繁中/英文都是完整一句。
    #[test]
    fn error_entries_have_all_three_languages() {
        assert_eq!(t(Key::SndOnlyWavMp3, Lang::ZhCn), "只支持 WAV 或 MP3 音频");
        assert_eq!(t(Key::CsvNoHistory, Lang::ZhCn), "还没有可导出的历史记录");
        assert_eq!(t(Key::AutostartBackendMissing, Lang::ZhCn), "找不到后台程序文件");
        assert_eq!(t(Key::JumpNotFound, Lang::ZhTw), "找不到這筆提醒，或它的落點打不開");
        assert!(t(Key::ImportNotSettings, Lang::En).contains("AgentBell"));
        assert_eq!(t1(Key::SndTooLarge, Lang::En, "12.3"), "The file is over 10 MB (12.3 MB); pick a shorter sound clip");
    }

    /// 事件标签与占位词现场翻译：旧数据的简中原词按语言换新，
    /// 认不出的（自定义类型、真实目录名、品牌名）原样保留。
    #[test]
    fn display_names_translate_placeholders_only() {
        for lang in Lang::all() {
            assert_eq!(translate_event_label(lang, "已完成"), t(Key::EventCompleted, lang));
            assert_eq!(translate_event_label(lang, "待处理"), t(Key::EventNeedsInput, lang));
            assert_eq!(translate_event_label(lang, "异常"), t(Key::EventError, lang));
            assert_eq!(translate_event_label(lang, "用量告警"), t(Key::EventUsage, lang));
            assert_eq!(translate_event_label(lang, "提醒"), t(Key::EventNotify, lang));
            assert_eq!(translate_agent_name(lang, "通用"), t(Key::AgentGeneric, lang));
            assert_eq!(translate_agent_name(lang, "智能体"), t(Key::AgentFallback, lang));
            assert_eq!(
                translate_project(lang, "本机"),
                Some(t(Key::PlaceholderLocal, lang))
            );
            assert_eq!(
                translate_project(lang, "未命名项目"),
                Some(t(Key::PlaceholderUnnamedProject, lang))
            );
            assert_eq!(translate_project(lang, "已隐藏"), Some(t(Key::PlaceholderHidden, lang)));
        }
        // 简中档与原词逐字一致（现状行为）。
        assert_eq!(translate_agent_name(Lang::ZhCn, "通用"), "通用");
        assert_eq!(translate_project(Lang::ZhCn, "已隐藏"), Some("已隐藏"));
        // 真实目录名、品牌名、自定义标签原样返回，绝不机翻。
        assert_eq!(translate_project(Lang::En, "agentbell"), None);
        assert_eq!(translate_agent_name(Lang::En, "ZCode"), "ZCode");
        assert_eq!(translate_event_label(Lang::En, "自定义类型"), "自定义类型");
        assert_eq!(translate_agent_name(Lang::ZhTw, "Claude Code"), "Claude Code");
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
        // 简中档原样；真实标题绝不机翻。
        assert_eq!(translate_title(Lang::ZhCn, "未命名对话 · a1b2c3"), "未命名对话 · a1b2c3");
        assert_eq!(translate_title(Lang::En, "重构登录模块"), "重构登录模块");
    }

    /// 工具确认三语拼句：命令做参数、理由括注，与映射层简中句式一一对应。
    #[test]
    fn tool_confirm_sentence_composes_in_three_languages() {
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
        // 只有工具名：与映射层「工具 X 请求确认」现状口径一致。
        let bare = ToolConfirm {
            tool: Some("Edit".into()),
            ..ToolConfirm::default()
        };
        assert_eq!(tool_confirm_sentence(&bare, Lang::ZhCn).unwrap(), "工具 Edit 请求确认");
        assert_eq!(tool_confirm_sentence(&bare, Lang::En).unwrap(), "Tool Edit needs your confirmation");
        // 理由与参数同文：不重复展示（与映射层一致）。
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
            "某个工具：ls"
        );
        // 旧数据没有结构：保底显示原 message。
        assert_eq!(
            localize_message(Lang::En, "工具 Bash 请求确认", None),
            "工具 Bash 请求确认"
        );
        // 新数据带结构：按语言现场重拼（参数原文不翻译）。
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
        // 空对象也能解析（字段全 default）。
        let parsed: ToolConfirm = serde_json::from_str("{}").unwrap();
        assert!(parsed.is_empty());
    }
}
