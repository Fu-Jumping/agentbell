//! 命令行工具的五语文案词典：帮助说明、各命令结果里的提示与报错。
//!
//! 设计取舍（与桌面端 `agentbell_core::i18n` 同一套思路）：
//! - 静态词典查表，不引第三方翻译库；词条以简体中文为基准语；
//! - 只收「给人看」的文字：写给别的程序读的配置内容（各家插件的描述、市场清单、
//!   技能说明）与结果数据的字段名不进词典，也不随语言变化；
//! - 相同句式合并成带占位的词条（`{0}` `{1}` `{2}`），由 [`tf`] 单遍替换。
//!
//! 改某种语言的译文时，占位符要与其他语言保持一致——自动检查会逐条核对。

use agentbell_core::i18n::Lang;
use crate::lang_pref;

/// 词条编号：命令行工具里每一句固定文案一项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliKey {
    ActionNewZcodeSessionApply,
    ActionNewZcodeSessionHooks,
    ChangeEventUpdated,
    ChangeHooksEnabled,
    ChangeMcpRegistered,
    ChangeSkillWrittenZcode,
    ChangeUserHooksKept,
    DoctorFail,
    DoctorFixLine,
    DoctorPass,
    DoctorTitle,
    DoctorWarn,
    DumpHintZcode,
    ErrAgentUnsupported,
    ErrAutostartWriteFailed,
    ErrConfigInvalidJson,
    ErrConfigTopNotObject,
    ErrCopyFailed,
    ErrCreateSkillDirFailed,
    ErrDaemonNotRunning,
    ErrDaemonUnreachable,
    ErrExeNotFoundTried,
    ErrHooksEventNotArray,
    ErrHooksEventsNotObject,
    ErrHooksNotObject,
    ErrInstallFailed,
    ErrLocateExe,
    ErrLocateExeDir,
    ErrMcpNotObject,
    ErrMcpServersNotObject,
    ErrNoInstallableExe,
    ErrReplaceFailed,
    ErrReplaceFailedOldKept,
    ErrSetupFailed,
    ErrUninstallFailed,
    ErrUsageNoSessionsDir,
    ErrUsageNoSnapshot,
    ErrWriteFailed,
    ErrWriteSkillFailed,
    ErrZcodeNotFound,
    ErrZcodeUninstallNoDryRun,
    FixRunInstall,
    FixSetupThenInstall,
    FixStartDaemon,
    HelpAbout,
    HelpCmdAck,
    HelpCmdAckOne,
    HelpCmdDoctor,
    HelpCmdHook,
    HelpCmdInstall,
    HelpCmdList,
    HelpCmdMute,
    HelpCmdNotify,
    HelpCmdOpen,
    HelpCmdQuit,
    HelpCmdSetup,
    HelpCmdStatus,
    HelpCmdUninstall,
    HelpCmdUnmute,
    HelpCmdUsage,
    HelpDryRun,
    HelpHookDumpStdin,
    HelpInstallDumpStdin,
    HelpOpenTab,
    HelpOpenView,
    HelpSetupNoAutostart,
    HelpUsageJson,
    HintStartUnix,
    HintStartWindows,
    ItemAgentIntegration,
    ItemDaemonProcess,
    ItemDataDir,
    NoteBackupExpired,
    NoteNoManagedEntries,
    NoteRestoredFromBackup,
    NoteRestoreInterrupted,
    SepItems,
    TraeDetail,
    UsageLine,
    UsageResetsIn,
    UsageSnapshotTime,
    UsageSnapshotTimeUnknown,
    UsageTitle,
    UsageWindowReset,
    WbAllPassed,
    WbCheckWithDetail,
    WbHookEventsDetail,
    WbItemHookEvents,
    WbItemLocalMarket,
    WbItemMcpService,
    WbItemPluginEnabled,
    WbItemPluginRegistered,
    WbItemSkill,
    WbSomeFailed,
    WordInstalled,
    WordNotInstalled,
    WordNotRegistered,
    WordRegistered,
    ZcodeDetailMissingExe,
    ZcodeDetailNotConnected,
    ZcodeDetailPass,
}
 
impl CliKey {
    /// 全部词条（自动检查遍历用；与枚举一一对应）。只有自动检查用到，平时不编进程序。
    #[cfg(test)]
    pub const ALL: &'static [CliKey] = &[
        CliKey::ActionNewZcodeSessionApply,
        CliKey::ActionNewZcodeSessionHooks,
        CliKey::ChangeEventUpdated,
        CliKey::ChangeHooksEnabled,
        CliKey::ChangeMcpRegistered,
        CliKey::ChangeSkillWrittenZcode,
        CliKey::ChangeUserHooksKept,
        CliKey::DoctorFail,
        CliKey::DoctorFixLine,
        CliKey::DoctorPass,
        CliKey::DoctorTitle,
        CliKey::DoctorWarn,
        CliKey::DumpHintZcode,
        CliKey::ErrAgentUnsupported,
        CliKey::ErrAutostartWriteFailed,
        CliKey::ErrConfigInvalidJson,
        CliKey::ErrConfigTopNotObject,
        CliKey::ErrCopyFailed,
        CliKey::ErrCreateSkillDirFailed,
        CliKey::ErrDaemonNotRunning,
        CliKey::ErrDaemonUnreachable,
        CliKey::ErrExeNotFoundTried,
        CliKey::ErrHooksEventNotArray,
        CliKey::ErrHooksEventsNotObject,
        CliKey::ErrHooksNotObject,
        CliKey::ErrInstallFailed,
        CliKey::ErrLocateExe,
        CliKey::ErrLocateExeDir,
        CliKey::ErrMcpNotObject,
        CliKey::ErrMcpServersNotObject,
        CliKey::ErrNoInstallableExe,
        CliKey::ErrReplaceFailed,
        CliKey::ErrReplaceFailedOldKept,
        CliKey::ErrSetupFailed,
        CliKey::ErrUninstallFailed,
        CliKey::ErrUsageNoSessionsDir,
        CliKey::ErrUsageNoSnapshot,
        CliKey::ErrWriteFailed,
        CliKey::ErrWriteSkillFailed,
        CliKey::ErrZcodeNotFound,
        CliKey::ErrZcodeUninstallNoDryRun,
        CliKey::FixRunInstall,
        CliKey::FixSetupThenInstall,
        CliKey::FixStartDaemon,
        CliKey::HelpAbout,
        CliKey::HelpCmdAck,
        CliKey::HelpCmdAckOne,
        CliKey::HelpCmdDoctor,
        CliKey::HelpCmdHook,
        CliKey::HelpCmdInstall,
        CliKey::HelpCmdList,
        CliKey::HelpCmdMute,
        CliKey::HelpCmdNotify,
        CliKey::HelpCmdOpen,
        CliKey::HelpCmdQuit,
        CliKey::HelpCmdSetup,
        CliKey::HelpCmdStatus,
        CliKey::HelpCmdUninstall,
        CliKey::HelpCmdUnmute,
        CliKey::HelpCmdUsage,
        CliKey::HelpDryRun,
        CliKey::HelpHookDumpStdin,
        CliKey::HelpInstallDumpStdin,
        CliKey::HelpOpenTab,
        CliKey::HelpOpenView,
        CliKey::HelpSetupNoAutostart,
        CliKey::HelpUsageJson,
        CliKey::HintStartUnix,
        CliKey::HintStartWindows,
        CliKey::ItemAgentIntegration,
        CliKey::ItemDaemonProcess,
        CliKey::ItemDataDir,
        CliKey::NoteBackupExpired,
        CliKey::NoteNoManagedEntries,
        CliKey::NoteRestoredFromBackup,
        CliKey::NoteRestoreInterrupted,
        CliKey::SepItems,
        CliKey::TraeDetail,
        CliKey::UsageLine,
        CliKey::UsageResetsIn,
        CliKey::UsageSnapshotTime,
        CliKey::UsageSnapshotTimeUnknown,
        CliKey::UsageTitle,
        CliKey::UsageWindowReset,
        CliKey::WbAllPassed,
        CliKey::WbCheckWithDetail,
        CliKey::WbHookEventsDetail,
        CliKey::WbItemHookEvents,
        CliKey::WbItemLocalMarket,
        CliKey::WbItemMcpService,
        CliKey::WbItemPluginEnabled,
        CliKey::WbItemPluginRegistered,
        CliKey::WbItemSkill,
        CliKey::WbSomeFailed,
        CliKey::WordInstalled,
        CliKey::WordNotInstalled,
        CliKey::WordNotRegistered,
        CliKey::WordRegistered,
        CliKey::ZcodeDetailMissingExe,
        CliKey::ZcodeDetailNotConnected,
        CliKey::ZcodeDetailPass,
    ];
}

/// 简中 / 繁中 / 英文 / 日文 / 西班牙文五列。
const fn entry(key: CliKey) -> (&'static str, &'static str, &'static str, &'static str, &'static str) {
    match key {
        CliKey::ActionNewZcodeSessionApply => (
            "请新建一个 ZCode 会话使变更生效",
            "請新建一個 ZCode 工作階段使變更生效",
            "Open a new ZCode session for the change to take effect",
            "変更を有効にするには、新しい ZCode セッションを開いてください",
            "Abre una sesión nueva de ZCode para que el cambio surta efecto",
        ),
        CliKey::ActionNewZcodeSessionHooks => (
            "请新建一个 ZCode 会话，hooks 才会生效",
            "請新建一個 ZCode 工作階段，hooks 才會生效",
            "Open a new ZCode session for the hooks to take effect",
            "hooks を有効にするには、新しい ZCode セッションを開いてください",
            "Abre una sesión nueva de ZCode para que los hooks surtan efecto",
        ),
        CliKey::ChangeEventUpdated => (
            "events.{0} 已更新 AgentBell 条目",
            "events.{0} 已更新 AgentBell 條目",
            "events.{0}: AgentBell entry updated",
            "events.{0} の AgentBell エントリを更新しました",
            "events.{0}: entrada de AgentBell actualizada",
        ),
        CliKey::ChangeHooksEnabled => (
            "hooks.enabled = true（注意：总开关打开后，配置里其他闲置 hooks 也会启用）",
            "hooks.enabled = true（注意：總開關打開後，設定裡其他閒置 hooks 也會啟用）",
            "hooks.enabled = true (note: once the master switch is on, other idle hooks in the config are enabled too)",
            "hooks.enabled = true（注意：マスタースイッチをオンにすると、設定内の他の未使用の hooks も有効になります）",
            "hooks.enabled = true (atención: al activar el interruptor general también se activan otros hooks inactivos de la configuración)",
        ),
        CliKey::ChangeMcpRegistered => (
            "mcp.servers.agentbell = stdio 接口服务",
            "mcp.servers.agentbell = stdio 介面服務",
            "mcp.servers.agentbell = stdio bridge service",
            "mcp.servers.agentbell = stdio 連携サービス",
            "mcp.servers.agentbell = servicio de enlace stdio",
        ),
        CliKey::ChangeSkillWrittenZcode => (
            "技能包 agentbell-notify 已写入 ~/.zcode/skills",
            "技能包 agentbell-notify 已寫入 ~/.zcode/skills",
            "Skill agentbell-notify written to ~/.zcode/skills",
            "スキル agentbell-notify を ~/.zcode/skills に書き込みました",
            "Skill agentbell-notify escrito en ~/.zcode/skills",
        ),
        CliKey::ChangeUserHooksKept => (
            "检测到 {0} 条用户已有的通知 hook：原样保留，AgentBell 条目追加在其后（链式转发，两边都会触发）",
            "偵測到 {0} 條使用者已有的通知 hook：原樣保留，AgentBell 條目附加在其後（鏈式轉發，兩邊都會觸發）",
            "Found {0} existing notification hook(s) of yours: kept as is, the AgentBell entry is appended after them (chained forwarding, both will fire)",
            "既存の通知 hook が {0} 件見つかりました：そのまま残し、AgentBell のエントリをその後ろに追加します（連鎖転送。両方が実行されます）",
            "Se detectaron {0} hook(s) de notificación propios: se conservan tal cual y la entrada de AgentBell se añade después (reenvío en cadena, se disparan ambos)",
        ),
        CliKey::DoctorFail => (
            "失败",
            "失敗",
            "FAIL",
            "失敗",
            "FALLO",
        ),
        CliKey::DoctorFixLine => (
            "       修复：{0}",
            "       修復：{0}",
            "       Fix: {0}",
            "       修復：{0}",
            "       Corrección: {0}",
        ),
        CliKey::DoctorPass => (
            "通过",
            "通過",
            "PASS",
            "通過",
            "OK",
        ),
        CliKey::DoctorTitle => (
            "AgentBell 自检 {0}",
            "AgentBell 自我檢查 {0}",
            "AgentBell self-check {0}",
            "AgentBell セルフチェック {0}",
            "Autodiagnóstico de AgentBell {0}",
        ),
        CliKey::DoctorWarn => (
            "警告",
            "警告",
            "WARN",
            "警告",
            "AVISO",
        ),
        CliKey::DumpHintZcode => (
            "真实 payload 落盘在 %LOCALAPPDATA%\\AgentBell\\logs\\payload-zcode-*.json，采集完请重跑 install 去掉该开关",
            "真實 payload 落盤在 %LOCALAPPDATA%\\AgentBell\\logs\\payload-zcode-*.json，採集完請重跑 install 去掉該開關",
            "Real payloads are saved to %LOCALAPPDATA%\\AgentBell\\logs\\payload-zcode-*.json; once done, rerun install to turn this option off",
            "実際の payload は %LOCALAPPDATA%\\AgentBell\\logs\\payload-zcode-*.json に保存されます。収集が終わったら install を再実行してこのオプションを外してください",
            "Los payloads reales se guardan en %LOCALAPPDATA%\\AgentBell\\logs\\payload-zcode-*.json; cuando termines, vuelve a ejecutar install para quitar esta opción",
        ),
        CliKey::ErrAgentUnsupported => (
            "暂不支持的智能体：{0}",
            "暫不支援的智慧代理：{0}",
            "Assistant not supported yet: {0}",
            "未対応のエージェントです：{0}",
            "Asistente aún no compatible: {0}",
        ),
        CliKey::ErrAutostartWriteFailed => (
            "写入开机自启失败：{0}",
            "寫入開機自動啟動失敗：{0}",
            "Failed to register launch at startup: {0}",
            "ログイン時の自動起動の登録に失敗しました：{0}",
            "Error al registrar el inicio automático: {0}",
        ),
        CliKey::ErrConfigInvalidJson => (
            "配置不是合法 JSON：{0}",
            "設定不是合法 JSON：{0}",
            "Config is not valid JSON: {0}",
            "設定が正しい JSON ではありません：{0}",
            "La configuración no es JSON válido: {0}",
        ),
        CliKey::ErrConfigTopNotObject => (
            "配置顶层不是对象",
            "設定頂層不是物件",
            "Top level of the config is not an object",
            "設定の最上位がオブジェクトではありません",
            "El nivel superior de la configuración no es un objeto",
        ),
        CliKey::ErrCopyFailed => (
            "复制 {0} 失败：{1}",
            "複製 {0} 失敗：{1}",
            "Failed to copy {0}: {1}",
            "{0} のコピーに失敗しました：{1}",
            "Error al copiar {0}: {1}",
        ),
        CliKey::ErrCreateSkillDirFailed => (
            "创建技能目录失败：{0}",
            "建立技能目錄失敗：{0}",
            "Failed to create the skill folder: {0}",
            "スキルフォルダーの作成に失敗しました：{0}",
            "Error al crear la carpeta de skills: {0}",
        ),
        CliKey::ErrDaemonNotRunning => (
            "后台未运行：{0}",
            "背景程式未執行：{0}",
            "Background app is not running: {0}",
            "バックグラウンドアプリが起動していません：{0}",
            "La app en segundo plano no está en ejecución: {0}",
        ),
        CliKey::ErrDaemonUnreachable => (
            "后台未运行或不可达：{0}",
            "背景程式未執行或無法連線：{0}",
            "Background app is not running or unreachable: {0}",
            "バックグラウンドアプリが起動していないか、接続できません：{0}",
            "La app en segundo plano no está en ejecución o no responde: {0}",
        ),
        CliKey::ErrExeNotFoundTried => (
            "未找到 {0}（尝试过 {1}）",
            "找不到 {0}（嘗試過 {1}）",
            "{0} not found (tried {1})",
            "{0} が見つかりません（試した場所：{1}）",
            "No se encontró {0} (se probó {1})",
        ),
        CliKey::ErrHooksEventNotArray => (
            "hooks.events.{0} 不是数组",
            "hooks.events.{0} 不是陣列",
            "hooks.events.{0} is not an array",
            "hooks.events.{0} が配列ではありません",
            "hooks.events.{0} no es una matriz",
        ),
        CliKey::ErrHooksEventsNotObject => (
            "hooks.events 不是对象",
            "hooks.events 不是物件",
            "hooks.events is not an object",
            "hooks.events がオブジェクトではありません",
            "hooks.events no es un objeto",
        ),
        CliKey::ErrHooksNotObject => (
            "hooks 不是对象",
            "hooks 不是物件",
            "hooks is not an object",
            "hooks がオブジェクトではありません",
            "hooks no es un objeto",
        ),
        CliKey::ErrInstallFailed => (
            "接入失败：{0}",
            "接入失敗：{0}",
            "Integration failed: {0}",
            "連携に失敗しました：{0}",
            "La integración falló: {0}",
        ),
        CliKey::ErrLocateExe => (
            "无法定位 {0}",
            "無法定位 {0}",
            "Cannot locate {0}",
            "{0} を特定できません",
            "No se pudo localizar {0}",
        ),
        CliKey::ErrLocateExeDir => (
            "无法定位当前程序目录",
            "無法定位目前程式目錄",
            "Cannot locate the current program folder",
            "現在のプログラムフォルダーを特定できません",
            "No se pudo localizar la carpeta del programa actual",
        ),
        CliKey::ErrMcpNotObject => (
            "mcp 不是对象",
            "mcp 不是物件",
            "mcp is not an object",
            "mcp がオブジェクトではありません",
            "mcp no es un objeto",
        ),
        CliKey::ErrMcpServersNotObject => (
            "mcp.servers 不是对象",
            "mcp.servers 不是物件",
            "mcp.servers is not an object",
            "mcp.servers がオブジェクトではありません",
            "mcp.servers no es un objeto",
        ),
        CliKey::ErrNoInstallableExe => (
            "同目录下没有找到可安装的 AgentBell 程序",
            "同目錄下沒有找到可安裝的 AgentBell 程式",
            "No installable AgentBell program found in this folder",
            "同じフォルダーにインストール可能な AgentBell プログラムが見つかりません",
            "No se encontró ningún programa de AgentBell instalable en esta carpeta",
        ),
        CliKey::ErrReplaceFailed => (
            "替换失败：{0}",
            "替換失敗：{0}",
            "Replace failed: {0}",
            "置き換えに失敗しました：{0}",
            "Error al reemplazar: {0}",
        ),
        CliKey::ErrReplaceFailedOldKept => (
            "替换 {0} 失败（旧文件已留作 .old）：{1}",
            "替換 {0} 失敗（舊檔已保留為 .old）：{1}",
            "Failed to replace {0} (the old file was kept as .old): {1}",
            "{0} の置き換えに失敗しました（旧ファイルは .old として保存済み）：{1}",
            "Error al reemplazar {0} (el archivo antiguo se conservó como .old): {1}",
        ),
        CliKey::ErrSetupFailed => (
            "安装失败：{0}",
            "安裝失敗：{0}",
            "Install failed: {0}",
            "インストールに失敗しました：{0}",
            "La instalación falló: {0}",
        ),
        CliKey::ErrUninstallFailed => (
            "卸载失败：{0}",
            "解除安裝失敗：{0}",
            "Removal failed: {0}",
            "連携解除に失敗しました：{0}",
            "No se pudo quitar la integración: {0}",
        ),
        CliKey::ErrUsageNoSessionsDir => (
            "未找到 Codex 会话目录（未安装 Codex 或目录被移走）",
            "找不到 Codex 工作階段目錄（未安裝 Codex 或目錄被移走）",
            "Codex sessions folder not found (Codex is not installed or the folder was moved)",
            "Codex のセッションフォルダーが見つかりません（Codex が未インストールか、フォルダーが移動されています）",
            "No se encontró la carpeta de sesiones de Codex (Codex no está instalado o la carpeta se movió)",
        ),
        CliKey::ErrUsageNoSnapshot => (
            "最近的 Codex 会话文件里没有可用的额度快照（可能久未使用或由 API Key 登录）",
            "最近的 Codex 工作階段檔案裡沒有可用的額度快照（可能久未使用或以 API Key 登入）",
            "No usable quota snapshot in the recent Codex session files (not used for a while, or signed in with an API key)",
            "最近の Codex セッションファイルに利用できる残量スナップショットがありません（長期間使っていないか、API キーでログインしています）",
            "Los archivos de sesión recientes de Codex no contienen una instantánea de cuota utilizable (lleva tiempo sin usarse o iniciaste sesión con una API key)",
        ),
        CliKey::ErrWriteFailed => (
            "写入失败：{0}",
            "寫入失敗：{0}",
            "Write failed: {0}",
            "書き込みに失敗しました：{0}",
            "Error al escribir: {0}",
        ),
        CliKey::ErrWriteSkillFailed => (
            "写入技能失败：{0}",
            "寫入技能失敗：{0}",
            "Failed to write the skill: {0}",
            "スキルの書き込みに失敗しました：{0}",
            "Error al escribir el skill: {0}",
        ),
        CliKey::ErrZcodeNotFound => (
            "未检测到 ZCode（~/.zcode/cli/config.json）",
            "未偵測到 ZCode（~/.zcode/cli/config.json）",
            "ZCode not detected (~/.zcode/cli/config.json)",
            "ZCode が見つかりません（~/.zcode/cli/config.json）",
            "No se detectó ZCode (~/.zcode/cli/config.json)",
        ),
        CliKey::ErrZcodeUninstallNoDryRun => (
            "ZCode 卸载暂不支持 --dry-run",
            "ZCode 解除安裝暫不支援 --dry-run",
            "--dry-run is not supported for ZCode removal yet",
            "ZCode の連携解除はまだ --dry-run に対応していません",
            "Quitar la integración de ZCode aún no admite --dry-run",
        ),
        CliKey::FixRunInstall => (
            "运行 agentbell-cli install --agent {0}",
            "執行 agentbell-cli install --agent {0}",
            "Run agentbell-cli install --agent {0}",
            "agentbell-cli install --agent {0} を実行してください",
            "Ejecuta agentbell-cli install --agent {0}",
        ),
        CliKey::FixSetupThenInstall => (
            "运行 agentbell-cli setup 后再 install --agent {0}",
            "執行 agentbell-cli setup 後再 install --agent {0}",
            "Run agentbell-cli setup, then install --agent {0}",
            "agentbell-cli setup を実行してから install --agent {0} を実行してください",
            "Ejecuta agentbell-cli setup y luego install --agent {0}",
        ),
        CliKey::FixStartDaemon => (
            "启动 {0}",
            "啟動 {0}",
            "Start {0}",
            "{0} を起動してください",
            "Inicia {0}",
        ),
        CliKey::HelpAbout => (
            "AgentBell 命令行接入与运维工具",
            "AgentBell 命令列接入與維運工具",
            "AgentBell command-line tool for assistant integration and maintenance",
            "AgentBell のコマンドライン連携・保守ツール",
            "Herramienta de línea de comandos de AgentBell para integraciones y mantenimiento",
        ),
        CliKey::HelpCmdAck => (
            "确认全部提醒并收起卡片",
            "確認全部提醒並收起卡片",
            "Acknowledge all reminders and dismiss the cards",
            "すべてのリマインダーを確認済みにしてカードを閉じる",
            "Confirmar todos los recordatorios y cerrar las tarjetas",
        ),
        CliKey::HelpCmdAckOne => (
            "确认单条提醒",
            "確認單則提醒",
            "Acknowledge a single reminder",
            "リマインダーを 1 件だけ確認済みにする",
            "Confirmar un solo recordatorio",
        ),
        CliKey::HelpCmdDoctor => (
            "自检",
            "自我檢查",
            "Run self-checks",
            "セルフチェック",
            "Ejecutar el autodiagnóstico",
        ),
        CliKey::HelpCmdHook => (
            "作为智能体 hook 客户端运行：从 stdin 读取 payload，转成标准事件",
            "作為智慧代理的 hook 用戶端執行：從 stdin 讀取 payload，轉成標準事件",
            "Run as an assistant's hook client: read the payload from stdin and turn it into a standard event",
            "エージェントの hook クライアントとして実行：stdin から payload を読み込み、標準イベントに変換する",
            "Ejecutar como cliente hook de un asistente: lee el payload de stdin y lo convierte en un evento estándar",
        ),
        CliKey::HelpCmdInstall => (
            "接入某个智能体",
            "接入某個智慧代理",
            "Integrate an assistant",
            "エージェントを連携させる",
            "Integrar un asistente",
        ),
        CliKey::HelpCmdList => (
            "打开主界面的待处理列表（三区工作台；与 open list pending 等价）",
            "開啟主界面的待處理清單（三區工作台；等同 open list pending）",
            "Open the pending list in the main window (same as: open list pending)",
            "メイン画面の未対応一覧を開く（open list pending と同じ）",
            "Abrir la lista de pendientes en la ventana principal (equivale a: open list pending)",
        ),
        CliKey::HelpCmdMute => (
            "静音提示音与语音；不带参数为 30 分钟，0 取消",
            "靜音提示音與語音；不帶參數為 30 分鐘，0 取消",
            "Mute sounds and voice; defaults to 30 minutes, 0 cancels",
            "通知音と読み上げをミュート。引数なしは 30 分、0 で解除",
            "Silenciar sonidos y voz; sin argumentos, 30 minutos; 0 cancela",
        ),
        CliKey::HelpCmdNotify => (
            "从命令行主动发出一条提醒",
            "從命令列主動發出一則提醒",
            "Send a reminder directly from the command line",
            "コマンドラインから直接リマインダーを送信する",
            "Enviar un recordatorio directamente desde la línea de comandos",
        ),
        CliKey::HelpCmdOpen => (
            "打开主界面：open [overview|list|settings] [pending|history|agents]。 不带参数＝按上次停留的落点打开；页签只在 list 视图下生效。",
            "開啟主界面：open [overview|list|settings] [pending|history|agents]。 不帶參數＝依上次停留的位置開啟；頁籤只在 list 檢視下生效。",
            "Open the main window: open [overview|list|settings] [pending|history|agents]. With no arguments it opens where you left off; the tab only applies to the list view.",
            "メイン画面を開く：open [overview|list|settings] [pending|history|agents]。引数なしの場合は前回の位置で開く。タブは list ビューでのみ有効。",
            "Abrir la ventana principal: open [overview|list|settings] [pending|history|agents]. Sin argumentos abre donde lo dejaste; la pestaña solo se aplica a la vista de listas.",
        ),
        CliKey::HelpCmdQuit => (
            "让后台正常退出（释放托盘图标）",
            "讓背景程式正常結束（釋放系統匣圖示）",
            "Let the background app exit cleanly (releases the tray icon)",
            "バックグラウンドアプリを正常に終了させる（トレイアイコンを解放）",
            "Dejar que la app en segundo plano se cierre correctamente (libera el icono de la bandeja)",
        ),
        CliKey::HelpCmdSetup => (
            "安装到当前用户目录并注册开机自启",
            "安裝到目前使用者目錄並登錄開機自動啟動",
            "Install into the current user's folders and register launch at startup",
            "現在のユーザーのフォルダーにインストールし、ログイン時の自動起動を登録する",
            "Instalar en las carpetas del usuario actual y registrar el inicio automático",
        ),
        CliKey::HelpCmdStatus => (
            "查询后台状态",
            "查詢背景程式狀態",
            "Query the background app's status",
            "バックグラウンドアプリの状態を照会する",
            "Consultar el estado de la app en segundo plano",
        ),
        CliKey::HelpCmdUninstall => (
            "卸载某个智能体的接入",
            "解除安裝某個智慧代理的接入",
            "Remove an assistant's integration",
            "エージェントの連携を解除する",
            "Quitar la integración de un asistente",
        ),
        CliKey::HelpCmdUnmute => (
            "取消静音",
            "取消靜音",
            "Cancel mute",
            "ミュートを解除する",
            "Cancelar el silencio",
        ),
        CliKey::HelpCmdUsage => (
            "查询本机 Codex 额度快照（配额用量告警的数据源，只读不联网）",
            "查詢本機 Codex 額度快照（配額用量警示的資料來源，唯讀不連網）",
            "Show the local Codex quota snapshot (data source for quota alerts; read-only, no network)",
            "この PC の Codex 残量スナップショットを表示する（残量警告のデータソース。読み取りのみで通信しない）",
            "Mostrar la instantánea de cuota local de Codex (origen de las alertas de cuota; solo lectura, sin red)",
        ),
        CliKey::HelpDryRun => (
            "只输出将改动的内容，不落盘",
            "只輸出將變更的內容，不寫入磁碟",
            "Only print what would change; write nothing to disk",
            "変更内容の表示のみを行い、ディスクには書き込まない",
            "Solo mostrar lo que cambiaría; no escribir nada en disco",
        ),
        CliKey::HelpHookDumpStdin => (
            "把原始 stdin 落盘，便于采样真实 payload",
            "把原始 stdin 落盤，便於取樣真實 payload",
            "Save the raw stdin to disk to capture real payloads",
            "生の stdin をファイルに保存し、実際の payload を収集しやすくする",
            "Guardar el stdin sin procesar para capturar payloads reales",
        ),
        CliKey::HelpInstallDumpStdin => (
            "（仅 ZCode）hook 增加 --dump-stdin，用于采集真实 payload 验证字段",
            "（僅 ZCode）hook 加上 --dump-stdin，用於採集真實 payload 以驗證欄位",
            "(ZCode only) add --dump-stdin to the hook to capture real payloads for field verification",
            "（ZCode のみ）hook に --dump-stdin を追加し、実際の payload を収集して項目を検証する",
            "(solo ZCode) añade --dump-stdin al hook para capturar payloads reales y verificar campos",
        ),
        CliKey::HelpOpenTab => (
            "列表页签：pending（待处理）/ history（历史记录）/ agents（按助手与项目）",
            "清單頁籤：pending（待處理）/ history（歷史紀錄）/ agents（依助理與專案）",
            "List tab: pending / history / agents",
            "リストのタブ：pending（未対応）/ history（履歴）/ agents（エージェント別・プロジェクト別）",
            "Pestaña de listas: pending (pendientes) / history (historial) / agents (por agente y proyecto)",
        ),
        CliKey::HelpOpenView => (
            "一级视图：overview（概览）/ list（列表）/ settings（设置）",
            "一級檢視：overview（總覽）/ list（清單）/ settings（設定）",
            "Top-level view: overview / list / settings",
            "最上位ビュー：overview（概要）/ list（リスト）/ settings（設定）",
            "Vista de primer nivel: overview (resumen) / list (listas) / settings (ajustes)",
        ),
        CliKey::HelpSetupNoAutostart => (
            "不写入开机自启",
            "不寫入開機自動啟動",
            "Do not register launch at startup",
            "ログイン時の自動起動を登録しない",
            "No registrar el inicio automático",
        ),
        CliKey::HelpUsageJson => (
            "以 JSON 输出完整快照",
            "以 JSON 輸出完整快照",
            "Print the full snapshot as JSON",
            "スナップショット全体を JSON で出力する",
            "Mostrar la instantánea completa como JSON",
        ),
        CliKey::HintStartUnix => (
            "请从安装目录启动 agentbell；建议把它加入系统的登录自启动项。",
            "請從安裝目錄啟動 agentbell；建議把它加入系統的登入自動啟動項目。",
            "Start agentbell from the install folder; adding it to your login items is recommended.",
            "インストールフォルダーから agentbell を起動してください。ログイン時の自動起動に登録することをおすすめします。",
            "Inicia agentbell desde la carpeta de instalación; se recomienda añadirlo a los elementos de inicio de sesión.",
        ),
        CliKey::HintStartWindows => (
            "请从安装目录启动 agentbell.exe；若已有旧实例在运行，先退出旧实例。",
            "請從安裝目錄啟動 agentbell.exe；若已有舊實例在執行，先結束舊實例。",
            "Start agentbell.exe from the install folder; if an old instance is still running, quit it first.",
            "インストールフォルダーから agentbell.exe を起動してください。古いインスタンスが動いている場合は先に終了してください。",
            "Inicia agentbell.exe desde la carpeta de instalación; si una instancia antigua sigue en ejecución, ciérrala primero.",
        ),
        CliKey::ItemAgentIntegration => (
            "{0} 接入",
            "{0} 接入",
            "{0} integration",
            "{0} 連携",
            "Integración de {0}",
        ),
        CliKey::ItemDaemonProcess => (
            "后台进程",
            "背景程式",
            "Background app",
            "バックグラウンドアプリ",
            "App en segundo plano",
        ),
        CliKey::ItemDataDir => (
            "数据目录",
            "資料目錄",
            "Data folder",
            "データフォルダー",
            "Carpeta de datos",
        ),
        CliKey::NoteBackupExpired => (
            "备份已过期（原文件不存在）：{0}；",
            "備份已過期（原檔案不存在）：{0}；",
            "Backup expired (original file no longer exists): {0}; ",
            "バックアップが期限切れです（元のファイルが存在しません）：{0}；",
            "Copia de seguridad caducada (el archivo original ya no existe): {0}; ",
        ),
        CliKey::NoteNoManagedEntries => (
            "没有找到 AgentBell 托管条目",
            "沒有找到 AgentBell 託管條目",
            "No AgentBell-managed entries found",
            "AgentBell 管理のエントリは見つかりませんでした",
            "No se encontraron entradas gestionadas por AgentBell",
        ),
        CliKey::NoteRestoredFromBackup => (
            "已用安装前备份整体还原配置文件（安装后手工改动也回到安装前状态）",
            "已用安裝前備份整體還原設定檔（安裝後手動改動也回到安裝前狀態）",
            "Config restored as a whole from the pre-install backup (manual edits made after install are reverted too)",
            "インストール前のバックアップから設定ファイルを全体として復元しました（インストール後の手動変更もインストール前の状態に戻ります）",
            "Configuración restaurada por completo desde la copia previa a la instalación (los cambios manuales posteriores también vuelven al estado previo)",
        ),
        CliKey::NoteRestoreInterrupted => (
            "备份还原中断（备份已保留，可修复后重跑卸载）：{0}；",
            "備份還原中斷（備份已保留，可修復後重跑解除安裝）：{0}；",
            "Backup restore interrupted (the backup is kept; fix the issue and rerun removal): {0}; ",
            "バックアップからの復元が中断されました（バックアップは保持されています。修復後に連携解除を再実行してください）：{0}；",
            "Restauración interrumpida (la copia se conservó; corrige el problema y repite la desinstalación): {0}; ",
        ),
        CliKey::SepItems => (
            "；",
            "；",
            ", ",
            "、",
            ", ",
        ),
        CliKey::TraeDetail => (
            "{0}（{1} 个托管 hook；技能包 {2}；需在 Trae 设置 > Hooks 开启全局 Hook 并选「本地自动运行」）",
            "{0}（{1} 個託管 hook；技能包 {2}；需在 Trae 設定 > Hooks 開啟全域 Hook 並選「本地自動執行」）",
            "{0} ({1} managed hooks; skill {2}; in Trae Settings > Hooks turn on the global Hook and choose Local auto-run)",
            "{0}（管理 hook {1} 件；スキル {2}；Trae の設定 > Hooks でグローバル Hook を有効にし「ローカルで自動実行」を選んでください）",
            "{0} ({1} hooks gestionados; skill {2}; en Ajustes de Trae > Hooks activa el Hook global y elige «Ejecución local automática»)",
        ),
        CliKey::UsageLine => (
            "  {0}：已用 {1}%（剩 {2}%）· {3}",
            "  {0}：已用 {1}%（剩 {2}%）· {3}",
            "  {0}: {1}% used ({2}% left) · {3}",
            "  {0}：使用 {1}%（残り {2}%）· {3}",
            "  {0}: {1}% usado ({2}% libre) · {3}",
        ),
        CliKey::UsageResetsIn => (
            "{0}后重置（{1}）",
            "{0}後重設（{1}）",
            "resets in {0} ({1})",
            "{0}後にリセット（{1}）",
            "se reinicia en {0} ({1})",
        ),
        CliKey::UsageSnapshotTime => (
            "快照时间 {0}",
            "快照時間 {0}",
            "snapshot time {0}",
            "取得時刻 {0}",
            "hora de la instantánea: {0}",
        ),
        CliKey::UsageSnapshotTimeUnknown => (
            "快照时间未知",
            "快照時間不明",
            "snapshot time unknown",
            "取得時刻不明",
            "hora de la instantánea desconocida",
        ),
        CliKey::UsageTitle => (
            "Codex 额度快照（取自本机会话记录，{0}）",
            "Codex 額度快照（取自本機工作階段紀錄，{0}）",
            "Codex quota snapshot (from local session records, {0})",
            "Codex 残量スナップショット（この PC のセッション記録から取得、{0}）",
            "Instantánea de cuota de Codex (de los registros de sesión locales, {0})",
        ),
        CliKey::UsageWindowReset => (
            "窗口已重置（{0}），等待新数据",
            "視窗已重設（{0}），等待新資料",
            "window already reset ({0}), waiting for new data",
            "ウィンドウはリセット済み（{0}）。新しいデータを待機中",
            "la ventana ya se reinició ({0}), a la espera de datos nuevos",
        ),
        CliKey::WbAllPassed => (
            "{0}/{1} 项通过：插件已启用、{2} 个 hook、MCP、Skill",
            "{0}/{1} 項通過：外掛程式已啟用、{2} 個 hook、MCP、Skill",
            "{0}/{1} passed: plugin enabled, {2} hooks, MCP, Skill",
            "{0}/{1} 項目通過：プラグイン有効、{2} 個の hook、MCP、スキル",
            "{0}/{1} superadas: plugin activado, {2} hooks, MCP, skill",
        ),
        CliKey::WbCheckWithDetail => (
            "{0}（{1}）",
            "{0}（{1}）",
            "{0} ({1})",
            "{0}（{1}）",
            "{0} ({1})",
        ),
        CliKey::WbHookEventsDetail => (
            "{0} 个事件",
            "{0} 個事件",
            "{0} events",
            "{0} イベント",
            "{0} eventos",
        ),
        CliKey::WbItemHookEvents => (
            "Hook 事件",
            "Hook 事件",
            "Hook events",
            "Hook イベント",
            "Eventos de hook",
        ),
        CliKey::WbItemLocalMarket => (
            "本地市场",
            "本地市場",
            "Local marketplace",
            "ローカルマーケット",
            "Mercado local",
        ),
        CliKey::WbItemMcpService => (
            "MCP 服务",
            "MCP 服務",
            "MCP service",
            "MCP サービス",
            "Servicio MCP",
        ),
        CliKey::WbItemPluginEnabled => (
            "插件启用",
            "外掛程式啟用",
            "Plugin enabled",
            "プラグイン有効",
            "Plugin activado",
        ),
        CliKey::WbItemPluginRegistered => (
            "插件注册",
            "外掛程式登錄",
            "Plugin registered",
            "プラグイン登録",
            "Plugin registrado",
        ),
        CliKey::WbItemSkill => (
            "技能包",
            "技能包",
            "Skill",
            "スキル",
            "Skill",
        ),
        CliKey::WbSomeFailed => (
            "{0}/{1} 项通过；未通过：{2}",
            "{0}/{1} 項通過；未通過：{2}",
            "{0}/{1} passed; failed: {2}",
            "{0}/{1} 項目通過；未通過：{2}",
            "{0}/{1} superadas; fallidas: {2}",
        ),
        CliKey::WordInstalled => (
            "已安装",
            "已安裝",
            "installed",
            "インストール済み",
            "instalado",
        ),
        CliKey::WordNotInstalled => (
            "未安装",
            "未安裝",
            "not installed",
            "未インストール",
            "no instalado",
        ),
        CliKey::WordNotRegistered => (
            "未登记",
            "未登錄",
            "not registered",
            "未登録",
            "sin registrar",
        ),
        CliKey::WordRegistered => (
            "已登记",
            "已登錄",
            "registered",
            "登録済み",
            "registrado",
        ),
        CliKey::ZcodeDetailMissingExe => (
            "托管条目指向不存在的程序：{0}",
            "託管條目指向不存在的程式：{0}",
            "Managed entries point to a missing program: {0}",
            "管理エントリが存在しないプログラムを指しています：{0}",
            "Las entradas gestionadas apuntan a un programa que no existe: {0}",
        ),
        CliKey::ZcodeDetailNotConnected => (
            "未接入或 hooks 未启用",
            "未接入或 hooks 未啟用",
            "Not integrated, or hooks not enabled",
            "未連携、または hooks が無効です",
            "Sin integrar o con los hooks desactivados",
        ),
        CliKey::ZcodeDetailPass => (
            "{0} 个托管条目，hooks.enabled=true；MCP {1}；技能包 {2}",
            "{0} 個託管條目，hooks.enabled=true；MCP {1}；技能包 {2}",
            "{0} managed entries, hooks.enabled=true; MCP {1}; skill {2}",
            "管理エントリ {0} 件、hooks.enabled=true；MCP {1}；スキル {2}",
            "{0} entradas gestionadas, hooks.enabled=true; MCP {1}; skill {2}",
        ),
    }
}

/// 取词条：按语言返回那一句。
pub fn t(key: CliKey, lang: Lang) -> &'static str {
    let (zh_cn, zh_tw, en, ja, es) = entry(key);
    match lang {
        Lang::ZhCn => zh_cn,
        Lang::ZhTw => zh_tw,
        Lang::En => en,
        Lang::Ja => ja,
        Lang::Es => es,
    }
}

/// 带占位的词条组装：词内的 `{0}` `{1}` `{2}` … 按序号换成传入值。单遍扫描，
/// 传入值里的花括号不会被再次当成占位符展开（路径、报错原文里可能出现花括号）；
/// 词里没有对应序号时原样留着。
pub fn tf(key: CliKey, lang: Lang, args: &[&str]) -> String {
    let mut out = String::with_capacity(64);
    let mut rest = t(key, lang);
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            // 没有收尾花括号：按普通字符原样保留。
            out.push('{');
            rest = after;
            continue;
        };
        let filled = after[..close]
            .parse::<usize>()
            .ok()
            .and_then(|index| args.get(index).copied());
        match filled {
            Some(value) => out.push_str(value),
            None => {
                out.push('{');
                out.push_str(&after[..=close]);
            }
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// 按本次运行的语言取词条（语言怎么定见 `lang_pref::lang`）。
pub fn tr(key: CliKey) -> &'static str {
    t(key, lang_pref::lang())
}

/// 按本次运行的语言组装带占位的词条。
pub fn trf(key: CliKey, args: &[&str]) -> String {
    tf(key, lang_pref::lang(), args)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(text: &str) -> Vec<String> {
        let mut found = Vec::new();
        let mut rest = text;
        while let Some(open) = rest.find('{') {
            let after = &rest[open + 1..];
            if let Some(close) = after.find('}') {
                if after[..close].parse::<usize>().is_ok() {
                    found.push(rest[open..open + 2 + close].to_string());
                }
            }
            rest = after;
        }
        found.sort();
        found
    }

    /// 五种语言的译文都齐、都不为空。
    #[test]
    fn every_entry_has_all_five_languages() {
        for key in CliKey::ALL {
            let texts = [
                ("zh_cn", t(*key, Lang::ZhCn)),
                ("zh_tw", t(*key, Lang::ZhTw)),
                ("en", t(*key, Lang::En)),
                ("ja", t(*key, Lang::Ja)),
                ("es", t(*key, Lang::Es)),
            ];
            for (name, text) in texts {
                assert!(!text.trim().is_empty(), "{key:?} 的 {name} 译文为空");
            }
        }
    }

    /// 占位符五种语言逐条一致，且除占位符外没有别的花括号。
    #[test]
    fn placeholders_match_across_languages() {
        for key in CliKey::ALL {
            let expected = placeholders(t(*key, Lang::ZhCn));
            for (name, lang) in [
                ("zh_tw", Lang::ZhTw),
                ("en", Lang::En),
                ("ja", Lang::Ja),
                ("es", Lang::Es),
            ] {
                let text = t(*key, lang);
                assert_eq!(placeholders(text), expected, "{key:?} 的 {name} 译文占位符与简中不一致");
                let bare = {
                    let mut s = text.to_string();
                    for token in &expected {
                        s = s.replace(token.as_str(), "");
                    }
                    s
                };
                assert!(!bare.contains('{') && !bare.contains('}'), "{key:?} 的 {name} 译文有多余的花括号：{text}");
            }
        }
    }

    /// 占位符按序号填值；传入值里的花括号不会被二次展开；没有对应序号的占位符原样保留。
    #[test]
    fn tf_fills_placeholders_in_one_pass() {
        let filled = tf(
            CliKey::ErrExeNotFoundTried,
            Lang::Ja,
            &["agentbell-mcp.exe", "C:\\{1}\\x"],
        );
        assert_eq!(filled, "agentbell-mcp.exe が見つかりません（試した場所：C:\\{1}\\x）");
        assert_eq!(tf(CliKey::ItemAgentIntegration, Lang::En, &["ZCode"]), "ZCode integration");
        // 传少了参数：缺的占位符原样留着，不崩溃。
        assert!(tf(CliKey::ErrCopyFailed, Lang::ZhCn, &["a"]).contains("{1}"));
    }
}
