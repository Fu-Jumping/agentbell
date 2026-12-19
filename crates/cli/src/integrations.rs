use crate::i18n_cli::{tr, trf, CliKey};
use agentbell_core::i18n::Lang;
use agentbell_core::{paths, VERSION};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const BEGIN: &str = "# agentbell:managed:begin";
const END: &str = "# agentbell:managed:end";

const QODER_KEY: &str = "agentbell@local";
const QODER_NAME: &str = "agentbell";

const WB_MARKET: &str = "agentbell-local";
const WB_NAME: &str = "agentbell";
const WB_KEY: &str = "agentbell@agentbell-local";
const WB_MCP_KEY: &str = "agentbell";
const WB_SKILL_NAME: &str = "agentbell-notify";

const CODEX_MARKET: &str = "agentbell-local";
const CODEX_NAME: &str = "agentbell";
const CODEX_KEY: &str = "agentbell@agentbell-local";

const DSH_PKG: &str = "agentbell-dsh-plugin";
const MAX_CONFIG_READ_BYTES: u64 = 4 * 1024 * 1024;
const MAX_BACKUP_RESTORE_BYTES: u64 = 16 * 1024 * 1024;

/// 收集一次接入/卸载要落盘的路径、语义变更与备份，dry-run 时只记录不执行。
struct Journal {
    dry_run: bool,
    agent: &'static str,
    /// 接入为 true：改动任何助手配置文件前先备份原文件到数据目录；
    /// 卸载为 false：卸载只做还原与清理，再生成备份会覆盖安装前那份，一键还原就失效了。
    record_backups: bool,
    paths: Vec<String>,
    changes: Vec<String>,
    backups: Vec<String>,
    cli_source: Option<String>,
}

impl Journal {
    /// 接入用（改动前自动备份）。
    fn new(agent: &'static str, dry_run: bool) -> Self {
        Self {
            dry_run,
            agent,
            record_backups: true,
            paths: Vec::new(),
            changes: Vec::new(),
            backups: Vec::new(),
            cli_source: None,
        }
    }

    /// 卸载用（只还原、不生成新备份）。
    fn new_without_backup(agent: &'static str, dry_run: bool) -> Self {
        Self {
            record_backups: false,
            ..Journal::new(agent, dry_run)
        }
    }

    fn change(&mut self, msg: impl Into<String>) {
        self.changes.push(msg.into());
    }

    fn note_path(&mut self, path: &Path) {
        self.paths.push(path.to_string_lossy().to_string());
    }

    fn write(&mut self, path: &Path, data: &[u8]) -> Result<bool, String> {
        let unchanged = agentbell_core::util::read_bounded_bytes(path, data.len() as u64)
            .map(|cur| cur == data)
            .unwrap_or(false);
        if unchanged {
            return Ok(false);
        }
        self.note_path(path);
        if self.dry_run {
            return Ok(true);
        }
        if self.record_backups && !agentbell_owned(path) {
            if path.exists() {
                if let Some(backup) = backup_to_data_dir(self.agent, path)? {
                    self.backups.push(backup.to_string_lossy().to_string());
                }
            } else {
                // 新创建的宿主配置文件记录到 manifest，卸载还原时可精确清理。
                record_created_file(self.agent, path)?;
            }
        }
        atomic_write(path, data)?;
        Ok(true)
    }

    fn write_owned(&mut self, path: &Path, data: &[u8]) -> Result<bool, String> {
        let unchanged = agentbell_core::util::read_bounded_bytes(path, data.len() as u64)
            .map(|cur| cur == data)
            .unwrap_or(false);
        if unchanged {
            return Ok(false);
        }
        self.note_path(path);
        if self.dry_run {
            return Ok(true);
        }
        atomic_write(path, data)?;
        Ok(true)
    }

    fn write_str(&mut self, path: &Path, text: &str) -> Result<bool, String> {
        self.write(path, text.as_bytes())
    }

    fn write_owned_str(&mut self, path: &Path, text: &str) -> Result<bool, String> {
        self.write_owned(path, text.as_bytes())
    }

    fn write_json(&mut self, path: &Path, value: &Value) -> Result<bool, String> {
        let mut rendered = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
        rendered.push('\n');
        self.write(path, rendered.as_bytes())
    }

    fn remove_dir(&mut self, dir: &Path) -> Result<bool, String> {
        if !dir.exists() {
            return Ok(false);
        }
        self.note_path(dir);
        if self.dry_run {
            return Ok(true);
        }
        std::fs::remove_dir_all(dir).map_err(|e| {
            trf(
                CliKey::ErrDeleteDirFailed,
                &[&dir.display().to_string(), &e.to_string()],
            )
        })?;
        Ok(true)
    }

    fn install_cli(&mut self, plugin_root: &Path) -> Result<bool, String> {
        self.install_cli_from(plugin_root, &cli_source()?)
    }

    fn install_cli_from(&mut self, plugin_root: &Path, src: &Path) -> Result<bool, String> {
        let exe_name = paths::cli_exe_name();
        let dest = plugin_root.join(exe_name);
        self.cli_source = Some(src.to_string_lossy().to_string());
        // 按内容比较：仅比文件大小会在版本升级但体积碰巧相同时漏掉更新。
        let unchanged = agentbell_core::util::files_equal(&dest, src);
        if unchanged {
            return Ok(false);
        }
        self.note_path(&dest);
        if self.dry_run {
            return Ok(true);
        }
        std::fs::create_dir_all(plugin_root).map_err(|e| {
            trf(
                CliKey::ErrCreateDirFailed,
                &[&plugin_root.display().to_string(), &e.to_string()],
            )
        })?;
        let tmp = plugin_root.join(format!(
            "{exe_name}.{}.{}.tmp",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        if let Err(e) = std::fs::copy(src, &tmp) {
            let _ = std::fs::remove_file(&tmp);
            return Err(trf(CliKey::ErrCopyFailed, &[exe_name, &e.to_string()]));
        }
        if let Err(e) = std::fs::rename(&tmp, &dest) {
            let _ = std::fs::remove_file(&tmp);
            return Err(trf(
                CliKey::ErrReplaceFailedName,
                &[exe_name, &e.to_string()],
            ));
        }
        Ok(true)
    }

    fn finish(self) -> Value {
        let mut out = json!({
            "ok": true,
            "agent": self.agent,
            "paths": self.paths,
            "changes": self.changes,
        });
        if self.dry_run {
            out["dry_run"] = json!(true);
        }
        if !self.backups.is_empty() {
            out["backups"] = json!(self.backups);
        }
        if let Some(src) = self.cli_source {
            out["cli_source"] = json!(src);
        }
        out
    }
}

fn home_dir() -> Result<PathBuf, String> {
    paths::home_dir().ok_or_else(|| tr(CliKey::ErrNoHomeDir).to_string())
}

fn ensure_exists(path: &Path, hint: &str) -> Result<(), String> {
    if path.exists() {
        Ok(())
    } else {
        Err(trf(
            CliKey::ErrNotFoundAt,
            &[hint, &path.display().to_string()],
        ))
    }
}

/// 优先使用已安装的 release 程序，缺失时回退当前可执行文件。
fn cli_source() -> Result<PathBuf, String> {
    paths::cli_source().map_err(|e| e.to_string())
}

fn forward_slash(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/* ---------------- 接入安全网：备份与一键还原（1.3 第 12 条） ---------------- */

/// 判断路径是否位于 AgentBell 自己的数据目录里。数据目录里的插件包、市场文件
/// 都是 install 生成的产物，丢了可以重新生成，不需要（也不应该）备份。
fn owned_by(root: &Path, path: &Path) -> bool {
    path.starts_with(root)
}

fn agentbell_owned(path: &Path) -> bool {
    owned_by(&paths::data_dir(), path)
}

/// 单个助手的备份目录：<数据目录>/backups/<助手>/。
fn agent_backup_dir_in(root: &Path, agent: &str) -> PathBuf {
    root.join(agent)
}

/// 备份文件名带原路径短哈希：既不含时间戳（同一文件重复计算路径稳定），
/// 又能避免同目录下不同子路径的同名配置文件（如多个 settings.json）互相碰撞。
fn backup_file_name(original: &Path) -> String {
    let base = original
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in original.to_string_lossy().to_lowercase().bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:08x}-{base}")
}

/// 标记新建宿主配置文件的 manifest 键前缀（还原时据此删掉由 install 新建的文件）。
const CREATED_PREFIX: &str = "__CREATED__:";

/// 备份清单：<备份根>/<助手>/manifest.json，内容是「备份文件名（或 __CREATED__:哈希）→ 原配置完整路径」。
/// 还原时靠它找到每个备份该回到哪里。
fn manifest_path_in(root: &Path, agent: &str) -> PathBuf {
    agent_backup_dir_in(root, agent).join("manifest.json")
}

fn read_manifest_in(root: &Path, agent: &str) -> BTreeMap<String, String> {
    agentbell_core::util::read_bounded_string(&manifest_path_in(root, agent), MAX_CONFIG_READ_BYTES)
        .ok()
        .and_then(|raw| serde_json::from_str::<BTreeMap<String, String>>(&raw).ok())
        .unwrap_or_default()
}

fn write_manifest_in(
    root: &Path,
    agent: &str,
    entries: &BTreeMap<String, String>,
) -> Result<(), String> {
    let data = serde_json::to_string_pretty(entries).map_err(|e| e.to_string())?;
    atomic_write(&manifest_path_in(root, agent), data.as_bytes())
        .map_err(|e| trf(CliKey::ErrWriteManifestFailed, &[&e]))
}

/// 记录由 install 新建的宿主配置文件，卸载一键还原时可删除它。
fn record_created_file_in(root: &Path, agent: &str, original: &Path) -> Result<(), String> {
    let mut entries = read_manifest_in(root, agent);
    let orig_str = original.to_string_lossy().to_string();
    if entries.values().any(|v| v == &orig_str) {
        return Ok(());
    }
    let dir = agent_backup_dir_in(root, agent);
    std::fs::create_dir_all(&dir).map_err(|e| {
        trf(
            CliKey::ErrCreateBackupDirFailed,
            &[&dir.display().to_string(), &e.to_string()],
        )
    })?;
    let key = format!("{CREATED_PREFIX}{}", backup_file_name(original));
    entries.insert(key, orig_str);
    write_manifest_in(root, agent, &entries)
}

fn record_created_file(agent: &str, original: &Path) -> Result<(), String> {
    record_created_file_in(&paths::backups_dir(), agent, original)
}

fn is_safe_backup_entry_name(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let mut comps = Path::new(name).components();
    matches!(
        (comps.next(), comps.next()),
        (Some(std::path::Component::Normal(_)), None)
    )
}

/// 把一个原配置文件备份到指定备份根；若清单里已记录该文件的安装前快照且文件仍在，
/// 保留最初那份安装前快照不被重复安装覆盖。返回备份文件路径（保留旧快照时也返回）。
fn backup_into(root: &Path, agent: &str, original: &Path) -> Result<Option<PathBuf>, String> {
    if !std::fs::symlink_metadata(original)
        .map(|m| m.file_type().is_file())
        .unwrap_or(false)
    {
        return Ok(None);
    }
    let dir = agent_backup_dir_in(root, agent);
    let name = backup_file_name(original);
    let backup = dir.join(&name);
    let mut entries = read_manifest_in(root, agent);
    let orig_str = original.to_string_lossy().to_string();
    let backup_is_regular = std::fs::symlink_metadata(&backup)
        .map(|m| m.file_type().is_file())
        .unwrap_or(false);
    if entries.get(&name).map(String::as_str) == Some(orig_str.as_str()) && backup_is_regular {
        return Ok(Some(backup));
    }
    if entries
        .iter()
        .any(|(k, v)| k.starts_with(CREATED_PREFIX) && v == &orig_str)
    {
        return Ok(None);
    }
    std::fs::create_dir_all(&dir).map_err(|e| {
        trf(
            CliKey::ErrCreateBackupDirFailed,
            &[&dir.display().to_string(), &e.to_string()],
        )
    })?;
    let data = agentbell_core::util::read_bounded_bytes(original, MAX_BACKUP_RESTORE_BYTES)
        .map_err(|e| {
            trf(
                CliKey::ErrBackupFailed,
                &[&original.display().to_string(), &e.to_string()],
            )
        })?;
    atomic_write(&backup, &data).map_err(|e| {
        trf(
            CliKey::ErrBackupFailed,
            &[&original.display().to_string(), &e],
        )
    })?;
    entries.insert(name, orig_str);
    write_manifest_in(root, agent, &entries)?;
    Ok(Some(backup))
}

/// 接入用的备份入口：备份到 AgentBell 数据目录（paths::backups_dir()）。
pub fn backup_to_data_dir(agent: &str, original: &Path) -> Result<Option<PathBuf>, String> {
    backup_into(&paths::backups_dir(), agent, original)
}

/// 还原结果：成功恢复或清理的（原路径, 备份路径），以及因原文件目录已不存在而跳过的。
pub struct RestoreReport {
    pub restored: Vec<(PathBuf, PathBuf)>,
    pub skipped: Vec<PathBuf>,
}

/// 单个备份能否还原：备份文件还在，且原配置所在的目录也还在
/// （卸载不去重建用户已经删掉的目录，那种条目按「过期备份」跳过）。
fn backup_restorable(backup: &Path, original: &Path) -> bool {
    backup.is_file() && original.parent().map(|p| p.is_dir()).unwrap_or(false)
}

/// 一键还原：把该助手记录的每个备份原子写回原路径（新建的宿主文件则删除）。dry-run 只核对、不落盘。
/// 全部成功且没有跳过条目时才删除该助手的备份目录；有跳过条目时保留备份以便后续处理。
fn restore_from(root: &Path, agent: &str, dry_run: bool) -> Result<RestoreReport, String> {
    let entries = read_manifest_in(root, agent);
    let mut report = RestoreReport {
        restored: Vec::new(),
        skipped: Vec::new(),
    };
    let mut created_to_remove: Vec<PathBuf> = Vec::new();
    for (name, original) in &entries {
        let target = PathBuf::from(original);
        if name.starts_with(CREATED_PREFIX) {
            let is_regular = std::fs::symlink_metadata(&target)
                .map(|m| m.file_type().is_file())
                .unwrap_or(false);
            if is_regular {
                created_to_remove.push(target);
            }
            continue;
        }
        if !is_safe_backup_entry_name(name) {
            return Err(trf(
                CliKey::ErrRestoreFailed,
                &[original, "invalid backup entry name"],
            ));
        }
        let backup = agent_backup_dir_in(root, agent).join(name);
        let backup_is_regular = std::fs::symlink_metadata(&backup)
            .map(|m| m.file_type().is_file())
            .unwrap_or(false);
        if !backup_is_regular {
            return Err(trf(
                CliKey::ErrBackupFileMissing,
                &[&backup.display().to_string()],
            ));
        }
        if !backup_restorable(&backup, &target) {
            report.skipped.push(target);
            continue;
        }
        report.restored.push((target, backup));
    }
    if dry_run {
        for p in created_to_remove {
            report.restored.push((p, PathBuf::new()));
        }
        return Ok(report);
    }
    if report.restored.is_empty() && created_to_remove.is_empty() {
        return Ok(report);
    }
    for (target, backup) in &report.restored {
        let data = agentbell_core::util::read_bounded_bytes(backup, MAX_BACKUP_RESTORE_BYTES)
            .map_err(|e| {
                trf(
                    CliKey::ErrRestoreFailed,
                    &[&target.display().to_string(), &e.to_string()],
                )
            })?;
        atomic_write(target, &data).map_err(|e| {
            trf(
                CliKey::ErrRestoreFailed,
                &[&target.display().to_string(), &e],
            )
        })?;
    }
    for target in created_to_remove {
        if let Err(e) = std::fs::remove_file(&target) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(trf(
                    CliKey::ErrRestoreFailed,
                    &[&target.display().to_string(), &e.to_string()],
                ));
            }
        }
        report.restored.push((target, PathBuf::new()));
    }
    if report.skipped.is_empty() {
        let dir = agent_backup_dir_in(root, agent);
        let _ = std::fs::remove_dir_all(&dir);
    }
    Ok(report)
}

/// 卸载用的一键还原入口：还原到 AgentBell 数据目录里的最近一次安装前备份。
pub fn restore_from_backup(agent: &str, dry_run: bool) -> Result<RestoreReport, String> {
    restore_from(&paths::backups_dir(), agent, dry_run)
}

/// 卸载开头的一键还原：有备份就还原并记录说明；失败不阻断卸载（退回精确移除）。
fn restore_note(agent: &str, dry_run: bool, j: &mut Journal) {
    match restore_from_backup(agent, dry_run) {
        Ok(report) if report.restored.is_empty() && report.skipped.is_empty() => {}
        Ok(report) => {
            for (original, _) in &report.restored {
                j.change(if dry_run {
                    trf(
                        CliKey::ChangeWillRestore,
                        &[&original.display().to_string()],
                    )
                } else {
                    trf(CliKey::ChangeRestored, &[&original.display().to_string()])
                });
            }
            for original in &report.skipped {
                j.change(trf(
                    CliKey::ChangeBackupStaleSkipped,
                    &[&original.display().to_string()],
                ));
            }
        }
        Err(e) => j.change(trf(CliKey::ChangeRestoreInterrupted, &[&e])),
    }
}

/// 「接入安全网」自检：接入备份是否存在、能否一键还原。
pub fn backup_health() -> Value {
    let root = paths::backups_dir();
    let mut restorable: Vec<String> = Vec::new();
    let mut stale: Vec<String> = Vec::new();
    let mut broken: Vec<String> = Vec::new();
    for agent in [
        "zcode",
        "claudecode",
        "qodercn",
        "workbuddy",
        "codex",
        "trae",
        "dsh",
    ] {
        for (name, original) in read_manifest_in(&root, agent) {
            if name.starts_with(CREATED_PREFIX) {
                continue;
            }
            let backup = agent_backup_dir_in(&root, agent).join(&name);
            let target = PathBuf::from(&original);
            if !backup.is_file() {
                broken.push(trf(CliKey::HealthBackupBroken, &[agent, &name]));
            } else if backup_restorable(&backup, &target) {
                restorable.push(format!("{agent} → {}", target.display()));
            } else {
                stale.push(trf(
                    CliKey::HealthBackupStale,
                    &[agent, &target.display().to_string()],
                ));
            }
        }
    }
    let status = if broken.is_empty() { "pass" } else { "warn" };
    let mut detail = if restorable.is_empty() {
        tr(CliKey::HealthNoBackups).to_string()
    } else {
        trf(
            CliKey::HealthRestorable,
            &[
                &restorable.len().to_string(),
                &restorable.join(tr(CliKey::SepItems)),
            ],
        )
    };
    if !stale.is_empty() {
        detail.push_str(&trf(
            CliKey::HealthStaleSuffix,
            &[&stale.join(tr(CliKey::SepItems))],
        ));
    }
    if !broken.is_empty() {
        detail.push_str(&trf(
            CliKey::HealthBrokenSuffix,
            &[&broken.join(tr(CliKey::SepItems))],
        ));
    }
    json!({
        "item": tr(CliKey::ItemBackupSafetyNet),
        "status": status,
        "detail": detail,
        "fix": if broken.is_empty() { String::new() } else { tr(CliKey::FixBackupBroken).to_string() },
    })
}

/// 统计 hooks 事件映射里用户自己（非 AgentBell 托管）的条目数，只看 watch 列出的
/// 事件。AgentBell 安装只替换自己带托管标记的条目，用户条目原样保留、AgentBell
/// 条目追加在其后——即「链式转发」：宿主按数组顺序依次执行，两边通知都会触发。
pub(crate) fn count_user_hook_entries(
    events: &Value,
    watch: &[&str],
    is_managed: fn(&Value) -> bool,
) -> usize {
    events
        .as_object()
        .map(|map| {
            watch
                .iter()
                .filter_map(|event| map.get(*event))
                .filter_map(|v| v.as_array())
                .map(|arr| arr.iter().filter(|entry| !is_managed(entry)).count())
                .sum()
        })
        .unwrap_or(0)
}

fn atomic_write(path: &Path, data: &[u8]) -> Result<(), String> {
    agentbell_core::util::atomic_write(path, data).map_err(|e| {
        trf(
            CliKey::ErrWritePathFailed,
            &[&path.display().to_string(), &e.to_string()],
        )
    })
}

fn read_json(path: &Path) -> Result<Value, String> {
    let raw =
        agentbell_core::util::read_bounded_string(path, MAX_CONFIG_READ_BYTES).map_err(|e| {
            trf(
                CliKey::ErrReadFailed,
                &[&path.display().to_string(), &e.to_string()],
            )
        })?;
    serde_json::from_str(&raw).map_err(|e| {
        trf(
            CliKey::ErrNotValidJson,
            &[&path.display().to_string(), &e.to_string()],
        )
    })
}

fn plugins_object<'a>(
    cfg: &'a mut Value,
    path: &Path,
) -> Result<&'a mut Map<String, Value>, String> {
    cfg.get_mut("plugins")
        .and_then(|p| p.as_object_mut())
        .ok_or_else(|| trf(CliKey::ErrNoPluginsObject, &[&path.display().to_string()]))
}

/// 删除托管登记项；返回删除数量。
fn prune_plugins(plugins: &mut Map<String, Value>, key: &str, app_row: &str) -> usize {
    let keys: Vec<String> = plugins
        .iter()
        .filter(|(k, v)| {
            k.as_str() == key
                || k.starts_with("agentbell@")
                || v.as_array()
                    .map(|entries| {
                        entries.iter().any(|entry| {
                            entry.get("appRowId").and_then(|r| r.as_str()) == Some(app_row)
                        })
                    })
                    .unwrap_or(false)
        })
        .map(|(k, _)| k.clone())
        .collect();
    for key in &keys {
        plugins.remove(key);
    }
    keys.len()
}

fn enable_plugin_in_settings(settings: &Path, key: &str, j: &mut Journal) -> Result<(), String> {
    if !settings.exists() {
        return Ok(());
    }
    let mut cfg = read_json(settings)?;
    let root = cfg.as_object_mut().ok_or_else(|| {
        trf(
            CliKey::ErrTopLevelNotObject,
            &[&settings.display().to_string()],
        )
    })?;
    let enabled = root
        .entry("enabledPlugins")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| {
            trf(
                CliKey::ErrEnabledPluginsNotObject,
                &[&settings.display().to_string()],
            )
        })?;
    if enabled.get(key).and_then(|v| v.as_bool()) == Some(true) {
        return Ok(());
    }
    enabled.insert(key.to_string(), json!(true));
    j.write_json(settings, &cfg)?;
    j.change(format!(
        "{}: enabledPlugins[{key}] = true",
        settings
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("settings.json")
    ));
    Ok(())
}

fn disable_plugin_in_settings(settings: &Path, key: &str, j: &mut Journal) -> Result<(), String> {
    if !settings.exists() {
        return Ok(());
    }
    let mut cfg = read_json(settings)?;
    let removed = cfg
        .get_mut("enabledPlugins")
        .and_then(|e| e.as_object_mut())
        .and_then(|e| e.remove(key))
        .is_some();
    if !removed {
        return Ok(());
    }
    j.write_json(settings, &cfg)?;
    j.change(trf(CliKey::ChangeRemoveEnabledPlugin, &[key]));
    Ok(())
}

/* ---------------- Claude Code ---------------- */

fn cc_home() -> Result<PathBuf, String> {
    let dir = home_dir()?.join(".claude");
    ensure_exists(&dir, tr(CliKey::HintClaudeCode))?;
    Ok(dir)
}

/// Claude Code 的 hook command 是 shell 字符串（非 argv），
/// 校验不含控制字符或换行，并转义双引号避免注入。
fn cc_hook_command(event: &str) -> Result<String, String> {
    let exe = cli_source().map(|p| forward_slash(&p))?;
    if exe.chars().any(|c| c.is_control()) {
        return Err(trf(CliKey::ErrIllegalPath, &[&exe]));
    }
    let escaped = exe.replace('"', "\\\"");
    Ok(format!(
        "\"{escaped}\" hook --agent claudecode --event {event} --managed-by agentbell"
    ))
}

fn cc_hooks() -> Result<Value, String> {
    // Claude Code 没有 PermissionRequest / PostToolUseFailure：
    // 审批等待用 Notification 事件承接。
    Ok(json!({
        "hooks": {
            "UserPromptSubmit": [{ "hooks": [{ "type": "command", "command": cc_hook_command("prompt")?, "timeout": 2 }] }],
            "Stop": [{ "hooks": [{ "type": "command", "command": cc_hook_command("stop")?, "timeout": 2 }] }],
            "Notification": [{ "hooks": [{ "type": "command", "command": cc_hook_command("permission")?, "timeout": 2 }] }],
        }
    }))
}

fn is_cc_managed(entry: &Value) -> bool {
    entry
        .get("hooks")
        .and_then(|h| h.as_array())
        .map(|hooks| {
            hooks.iter().any(|hook| {
                hook.get("command")
                    .and_then(|c| c.as_str())
                    .map(|c| {
                        c.contains("--managed-by agentbell")
                            || c.contains("agentbell-cli hook --agent claudecode")
                            || c.contains("agentbell-cli.exe hook --agent claudecode")
                    })
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

pub fn install_claudecode(dry_run: bool) -> Result<Value, String> {
    let home = cc_home()?;
    let settings = home.join("settings.json");
    let skill_target = home
        .join("skills")
        .join("agentbell-notify")
        .join("SKILL.md");

    let mut j = Journal::new("claudecode", dry_run);

    let mut cfg: Value = if settings.exists() {
        read_json(&settings)?
    } else {
        json!({})
    };
    // 链式转发检测（1.3 第 12 条）：用户已有的通知 hook 原样保留，
    // AgentBell 条目追加在其后，不覆盖。
    let user_hooks = cfg
        .get("hooks")
        .map(|events| {
            count_user_hook_entries(
                events,
                &["UserPromptSubmit", "Stop", "Notification"],
                is_cc_managed,
            )
        })
        .unwrap_or(0);
    if user_hooks > 0 {
        j.change(trf(CliKey::ChangeUserHooksKept, &[&user_hooks.to_string()]));
    }
    let root = cfg.as_object_mut().ok_or_else(|| {
        trf(
            CliKey::ErrTopLevelNotObject,
            &[&settings.display().to_string()],
        )
    })?;
    let hooks = root
        .entry("hooks".to_string())
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| tr(CliKey::ErrHooksNotObject).to_string())?;
    for (event, entries) in cc_hooks()?
        .get("hooks")
        .and_then(|h| h.as_object())
        .ok_or_else(|| tr(CliKey::ErrGeneratedHooksInvalid).to_string())?
    {
        let arr = hooks
            .entry(event.clone())
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| trf(CliKey::ErrHooksEventNotArrayShort, &[event]))?;
        let before = arr.len();
        arr.retain(|entry| !is_cc_managed(entry));
        arr.push(entries[0].clone());
        if arr.len() != before {
            j.change(trf(CliKey::ChangeHooksEventUpdated, &[event]));
        }
    }
    if j.write_json(&settings, &cfg)? {
        j.change(trf(
            CliKey::ChangeWrittenPath,
            &[&settings.display().to_string()],
        ));
    }

    if j.write_owned_str(&skill_target, crate::skill_markdown())? {
        j.change(trf(
            CliKey::ChangeSkillWritten,
            &["agentbell-notify", "~/.claude/skills"],
        ));
    }
    j.change(tr(CliKey::ChangeNewSessionClaude));
    Ok(j.finish())
}

pub fn uninstall_claudecode(dry_run: bool) -> Result<Value, String> {
    let home = home_dir()?.join(".claude");
    let settings = home.join("settings.json");
    let skill_dir = home.join("skills").join("agentbell-notify");

    let mut j = Journal::new_without_backup("claudecode", dry_run);
    restore_note("claudecode", dry_run, &mut j);

    if settings.exists() {
        let mut cfg = read_json(&settings)?;
        let mut removed = 0usize;
        if let Some(events) = cfg.get_mut("hooks").and_then(|h| h.as_object_mut()) {
            for (_, value) in events.iter_mut() {
                if let Some(arr) = value.as_array_mut() {
                    let before = arr.len();
                    arr.retain(|entry| !is_cc_managed(entry));
                    removed += before - arr.len();
                }
            }
        }
        if removed > 0 {
            if j.write_json(&settings, &cfg)? {
                j.change(trf(CliKey::ChangeRemovedHooks, &[&removed.to_string()]));
            }
        } else {
            j.change(tr(CliKey::ChangeNoManagedEntries));
        }
    }

    if j.remove_dir(&skill_dir)? {
        j.change(tr(CliKey::ChangeDeletedSkillDir));
    }
    Ok(j.finish())
}

/* ---------------- Trae ---------------- */

fn trae_home() -> Result<PathBuf, String> {
    let dir = paths::trae_dir().ok_or_else(|| tr(CliKey::ErrNoHomeDir).to_string())?;
    ensure_exists(&dir, tr(CliKey::HintTraeCn))?;
    Ok(dir)
}

/// Trae 的 hook 命令在 PowerShell（Windows）/ Bash 中执行。
/// Windows 下使用单引号并把 `'` 转义为 `''`，避免 `$`、双引号与反引号被 shell 展开。
fn trae_hook_command(event: &str) -> Result<String, String> {
    let exe = cli_source().map(|p| forward_slash(&p))?;
    if exe.chars().any(|c| c.is_control()) {
        return Err(trf(CliKey::ErrIllegalPath, &[&exe]));
    }
    #[cfg(windows)]
    let call = {
        let sq = exe.replace('\'', "''");
        format!("& '{sq}'")
    };
    #[cfg(not(windows))]
    let call = {
        let sq = exe.replace('\'', "'\"'\"'");
        format!("'{sq}'")
    };
    Ok(format!(
        "{call} hook --agent trae --event {event} --managed-by agentbell"
    ))
}

/// Trae 官方支持的事件里，AgentBell 只需要三个：
/// UserPromptSubmit（记录标题）、Stop（完成）、Notification（审批等待）。
/// 不注册 SessionStart：它只在新建会话时触发，与任务结果无关。
fn trae_hooks() -> Result<Value, String> {
    Ok(json!({
        "version": 1,
        "hooks": {
            "UserPromptSubmit": [{
                "matcher": "",
                "hooks": [{ "type": "command", "command": trae_hook_command("prompt")?, "timeout": 5 }]
            }],
            "Stop": [{
                "matcher": "",
                "loop_limit": 5,
                "hooks": [{ "type": "command", "command": trae_hook_command("stop")?, "timeout": 5 }]
            }],
            "Notification": [{
                "matcher": "",
                "hooks": [{ "type": "command", "command": trae_hook_command("permission")?, "timeout": 5 }]
            }],
        }
    }))
}

fn is_trae_managed(entry: &Value) -> bool {
    entry
        .get("hooks")
        .and_then(|h| h.as_array())
        .map(|hooks| {
            hooks.iter().any(|hook| {
                hook.get("command")
                    .and_then(|c| c.as_str())
                    .map(|c| c.contains("--managed-by agentbell"))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

pub fn install_trae(dry_run: bool) -> Result<Value, String> {
    let home = trae_home()?;
    let hooks_path = home.join("hooks.json");
    let skill_target = home
        .join("skills")
        .join("agentbell-notify")
        .join("SKILL.md");

    let mut j = Journal::new("trae", dry_run);

    let mut cfg: Value = if hooks_path.exists() {
        read_json(&hooks_path)?
    } else {
        json!({ "version": 1, "hooks": {} })
    };
    // 链式转发检测（1.3 第 12 条）：用户已有的通知 hook 原样保留，
    // AgentBell 条目追加在其后，不覆盖。
    let user_hooks = cfg
        .get("hooks")
        .map(|events| {
            count_user_hook_entries(
                events,
                &["UserPromptSubmit", "Stop", "Notification"],
                is_trae_managed,
            )
        })
        .unwrap_or(0);
    if user_hooks > 0 {
        j.change(trf(CliKey::ChangeUserHooksKept, &[&user_hooks.to_string()]));
    }
    let root = cfg.as_object_mut().ok_or_else(|| {
        trf(
            CliKey::ErrTopLevelNotObject,
            &[&hooks_path.display().to_string()],
        )
    })?;
    root.entry("version".to_string())
        .or_insert_with(|| json!(1));
    let hooks = root
        .entry("hooks".to_string())
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| tr(CliKey::ErrHooksNotObject).to_string())?;
    for (event, entries) in trae_hooks()?
        .get("hooks")
        .and_then(|h| h.as_object())
        .ok_or_else(|| tr(CliKey::ErrGeneratedHooksInvalid).to_string())?
    {
        let arr = hooks
            .entry(event.clone())
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| trf(CliKey::ErrHooksEventNotArrayShort, &[event]))?;
        let before = arr.len();
        let had_managed = arr.iter().any(is_trae_managed);
        arr.retain(|entry| !is_trae_managed(entry));
        arr.push(entries[0].clone());
        if had_managed || arr.len() != before {
            j.change(trf(CliKey::ChangeHooksEventUpdated, &[event]));
        }
    }
    if j.write_json(&hooks_path, &cfg)? {
        j.change(trf(
            CliKey::ChangeWrittenPath,
            &[&hooks_path.display().to_string()],
        ));
    }

    if j.write_owned_str(&skill_target, crate::skill_markdown())? {
        j.change(trf(
            CliKey::ChangeSkillWritten,
            &["agentbell-notify", "~/.trae-cn/skills"],
        ));
    }
    j.change(tr(CliKey::ChangeTraeEnableHint));
    j.change(tr(CliKey::ChangeTraeNoHooksPage));
    Ok(j.finish())
}

pub fn uninstall_trae(dry_run: bool) -> Result<Value, String> {
    let home = paths::trae_dir().ok_or_else(|| tr(CliKey::ErrNoHomeDir).to_string())?;
    let hooks_path = home.join("hooks.json");
    let skill_dir = home.join("skills").join("agentbell-notify");

    let mut j = Journal::new_without_backup("trae", dry_run);
    restore_note("trae", dry_run, &mut j);

    if hooks_path.exists() {
        let mut cfg = read_json(&hooks_path)?;
        let mut removed = 0usize;
        if let Some(events) = cfg.get_mut("hooks").and_then(|h| h.as_object_mut()) {
            for (_, value) in events.iter_mut() {
                if let Some(arr) = value.as_array_mut() {
                    let before = arr.len();
                    arr.retain(|entry| !is_trae_managed(entry));
                    removed += before - arr.len();
                }
            }
        }
        if removed > 0 {
            if j.write_json(&hooks_path, &cfg)? {
                j.change(trf(CliKey::ChangeRemovedHooks, &[&removed.to_string()]));
            }
        } else {
            j.change(tr(CliKey::ChangeNoManagedEntries));
        }
    }

    if j.remove_dir(&skill_dir)? {
        j.change(tr(CliKey::ChangeDeletedSkillDir));
    }
    Ok(j.finish())
}

/* ---------------- Qoder CN ---------------- */

fn qoder_manifest() -> Value {
    json!({
        "name": QODER_NAME,
        "displayName": "AgentBell",
        "version": VERSION,
        "description": "AgentBell：把 Qoder CN 的完成/审批事件转发给本地强提醒守护进程。",
    })
}

fn qoder_hook(event: &str, name: &str) -> Value {
    json!({
        "type": "command",
        "command": format!("${{QODER_PLUGIN_ROOT}}/{}", paths::cli_exe_name()),
        "args": ["hook", "--agent", "qodercn", "--event", event, "--managed-by", "agentbell"],
        "name": name,
        "timeout": 5,
    })
}

fn qoder_hooks() -> Value {
    json!({
        "description": "AgentBell: forward turn completion and approval prompts to the local reminder daemon.",
        "hooks": {
            "UserPromptSubmit": [{ "async": true, "hooks": [qoder_hook("prompt", "agentbell-prompt")] }],
            "Stop": [{ "async": true, "hooks": [qoder_hook("stop", "agentbell-stop")] }],
            "StopFailure": [{ "async": true, "hooks": [qoder_hook("error", "agentbell-stop-failure")] }],
            "PostToolUseFailure": [{ "async": true, "hooks": [qoder_hook("error", "agentbell-tool-failure")] }],
            "PermissionRequest": [{ "async": true, "hooks": [qoder_hook("permission", "agentbell-permission")] }],
            "Notification": [{ "async": true, "hooks": [qoder_hook("permission", "agentbell-notification")] }],
        }
    })
}

pub fn install_qoder(dry_run: bool) -> Result<Value, String> {
    let plugin_dir = home_dir()?.join(".qoder-cn").join("plugins");
    let registry = plugin_dir.join("installed_plugins_v2.json");
    ensure_exists(&registry, tr(CliKey::HintQoderCn))?;
    let settings = home_dir()?.join(".qoder-cn").join("settings.json");
    // 沿用 Qoder 本地插件先例（data@local）的安装位置：plugins/cache/local/<name>/<version>
    let root = plugin_dir
        .join("cache")
        .join("local")
        .join(QODER_NAME)
        .join(VERSION);

    let mut j = Journal::new("qodercn", dry_run);

    let manifest =
        serde_json::to_string_pretty(&qoder_manifest()).map_err(|e| e.to_string())? + "\n";
    let hooks = serde_json::to_string_pretty(&qoder_hooks()).map_err(|e| e.to_string())? + "\n";
    if j.write_owned_str(&root.join(".qoder-plugin").join("plugin.json"), &manifest)? {
        j.change(tr(CliKey::ChangeQoderPackage));
    }
    if j.write_owned_str(&root.join("hooks").join("hooks.json"), &hooks)? {
        j.change(tr(CliKey::ChangeQoderHooks));
    }
    if j.install_cli(&root)? {
        j.change(trf(
            CliKey::ChangeCopyTo,
            &[
                paths::cli_exe_name(),
                &root.join(paths::cli_exe_name()).display().to_string(),
            ],
        ));
    }

    let mut registry_value = read_json(&registry)?;
    let plugins = plugins_object(&mut registry_value, &registry)?;
    let removed = prune_plugins(plugins, QODER_KEY, "local:plugin:agentbell");
    if removed > 0 {
        j.change(trf(
            CliKey::ChangeRegistryReplaced,
            &["installed_plugins_v2.json", &removed.to_string()],
        ));
    }
    let install_path = root.to_string_lossy().to_string();
    let installed_at = now_iso();
    plugins.insert(
        QODER_KEY.to_string(),
        json!([{
            "scope": "user",
            "installPath": install_path,
            "version": VERSION,
            "installedAt": installed_at,
            "lastUpdated": installed_at,
            "displayName": "AgentBell",
            "appRowId": "local:plugin:agentbell",
        }]),
    );
    if j.write_json(&registry, &registry_value)? {
        j.change(trf(
            CliKey::ChangeRegistryRegistered,
            &["installed_plugins_v2.json", QODER_KEY],
        ));
    }
    enable_plugin_in_settings(&settings, QODER_KEY, &mut j)?;

    Ok(j.finish())
}

pub fn uninstall_qoder(dry_run: bool) -> Result<Value, String> {
    let plugin_dir = home_dir()?.join(".qoder-cn").join("plugins");
    let registry = plugin_dir.join("installed_plugins_v2.json");
    let settings = home_dir()?.join(".qoder-cn").join("settings.json");
    // 卸载时清理整个 local/agentbell 目录（含可能残留的旧版本目录）。
    let root = plugin_dir.join("cache").join("local").join(QODER_NAME);

    let mut j = Journal::new_without_backup("qodercn", dry_run);
    restore_note("qodercn", dry_run, &mut j);
    if registry.exists() {
        let mut registry_value = read_json(&registry)?;
        let plugins = plugins_object(&mut registry_value, &registry)?;
        let removed = if remove_plugin_key(plugins, QODER_KEY) {
            1
        } else {
            0
        };
        if removed > 0 && j.write_json(&registry, &registry_value)? {
            j.change(trf(
                CliKey::ChangeRegistryRemovedCount,
                &["installed_plugins_v2.json", &removed.to_string()],
            ));
        }
    }
    disable_plugin_in_settings(&settings, QODER_KEY, &mut j)?;
    if j.remove_dir(&root)? {
        j.change(tr(CliKey::ChangeDeletedQoderPluginDir));
    }
    Ok(j.finish())
}

/* ---------------- WorkBuddy ---------------- */

fn wb_market_root() -> Result<PathBuf, String> {
    Ok(home_dir()?
        .join(".workbuddy")
        .join("plugins")
        .join("marketplaces")
        .join(WB_MARKET))
}

fn wb_manifest() -> Value {
    json!({
        "name": WB_NAME,
        "version": VERSION,
        "description": "AgentBell：把 WorkBuddy 的完成/审批事件转发给本地强提醒守护进程。",
        "author": { "name": "AgentBell" },
        "hooks": "hooks/hooks.json",
    })
}

fn wb_marketplace() -> Value {
    json!({
        "name": WB_MARKET,
        "description": "AgentBell 托管本地插件市场",
        "plugins": [{
            "name": WB_NAME,
            "source": "./plugins/agentbell",
            "description": "AgentBell 强提醒接入插件",
            "version": VERSION,
        }],
    })
}

fn wb_hook(event: &str) -> Value {
    json!({
        "type": "command",
        "command": format!("\"${{CODEBUDDY_PLUGIN_ROOT}}/{}\" hook --agent workbuddy --event {event} --managed-by agentbell", paths::cli_exe_name()),
        // hook 内部 IPC 预算仅 120ms；2 秒足够覆盖进程启动，又不拖慢会话收尾。
        "timeout": 2,
    })
}

/// WorkBuddy CLI 实测支持的事件（来自 codebuddy-lite-wb.mjs 的 hook 枚举与 payload 构造）：
/// UserPromptSubmit / Stop / StopFailure / PostToolUseFailure / Notification / PermissionRequest。
/// 不注册 FinalStop：正常完成时它与 Stop 会同时触发，会产生重复卡片。
fn wb_hooks() -> Value {
    json!({
        "description": "AgentBell: forward WorkBuddy lifecycle events to the local reminder daemon.",
        "hooks": {
            "UserPromptSubmit": [{ "hooks": [wb_hook("prompt")] }],
            "Stop": [{ "hooks": [wb_hook("stop")] }],
            "StopFailure": [{ "hooks": [wb_hook("error")] }],
            "PostToolUseFailure": [{ "hooks": [wb_hook("error")] }],
            "Notification": [{ "hooks": [wb_hook("permission")] }],
            "PermissionRequest": [{ "hooks": [wb_hook("permission")] }],
        }
    })
}

/// WorkBuddy 用户级技能目录：放入后由宿主自动发现，无需写入注册表。
fn wb_skill_dir() -> Result<PathBuf, String> {
    Ok(home_dir()?.join(".workbuddy").join("skills"))
}

/// MCP 服务来源：优先正式安装目录，其次与 CLI 同目录。
fn wb_mcp_source() -> Result<PathBuf, String> {
    let name = paths::mcp_exe_name();
    let installed = paths::install_dir().join(name);
    if installed.exists() {
        return Ok(installed);
    }
    let sibling = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .parent()
        .map(|p| p.join(name))
        .ok_or_else(|| trf(CliKey::ErrLocateExe, &[name]))?;
    if sibling.exists() {
        Ok(sibling)
    } else {
        Err(trf(
            CliKey::ErrExeNotFoundTried,
            &[name, &sibling.display().to_string()],
        ))
    }
}

/// 只移除精确匹配的托管 key，不误伤其他市场里的同名插件。
fn remove_plugin_key(plugins: &mut Map<String, Value>, key: &str) -> bool {
    plugins.remove(key).is_some()
}

/// 在 ~/.workbuddy/mcp.json 登记 stdio MCP 服务；只改 agentbell 一项，保留其他服务。
fn wb_register_mcp(j: &mut Journal) -> Result<(), String> {
    let exe = match wb_mcp_source() {
        Ok(p) => p,
        // 没有 mcp.exe 时降级为只装 hooks + skill，不阻断整个接入。
        Err(e) => {
            j.change(trf(CliKey::ChangeMcpRegisterSkipped, &[&e]));
            return Ok(());
        }
    };
    let config = home_dir()?.join(".workbuddy").join("mcp.json");
    let mut cfg: Value = if config.exists() {
        read_json(&config)?
    } else {
        json!({ "mcpServers": {} })
    };
    let root = cfg
        .as_object_mut()
        .ok_or_else(|| trf(CliKey::ErrTopLevelNotObject, &["mcp.json"]))?;
    let servers = root
        .entry("mcpServers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| trf(CliKey::ErrFileMcpServersNotObject, &["mcp.json"]))?;
    let target = json!({
        "type": "stdio",
        "command": exe.to_string_lossy(),
        "args": [],
        "timeout": 30000,
        "disabled": false,
    });
    if servers.get(WB_MCP_KEY) == Some(&target) {
        return Ok(());
    }
    servers.insert(WB_MCP_KEY.to_string(), target);
    j.write_json(&config, &cfg)?;
    j.change(trf(
        CliKey::ChangeWbMcpRegistered,
        &[WB_MCP_KEY, &exe.display().to_string()],
    ));
    j.change(tr(CliKey::ChangeWbMcpTrustHint));
    Ok(())
}

fn wb_unregister_mcp(j: &mut Journal) -> Result<(), String> {
    let config = home_dir()?.join(".workbuddy").join("mcp.json");
    if !config.exists() {
        return Ok(());
    }
    let mut cfg = read_json(&config)?;
    let removed = cfg
        .get_mut("mcpServers")
        .and_then(|s| s.as_object_mut())
        .map(|servers| {
            // 只删自己登记的、command 指向 agentbell-mcp 的条目，避免误删用户同名服务。
            let ours = servers
                .get(WB_MCP_KEY)
                .and_then(|v| v.get("command"))
                .and_then(|c| c.as_str())
                .map(|c| c.contains(paths::mcp_exe_name()))
                .unwrap_or(false);
            if ours {
                servers.remove(WB_MCP_KEY).is_some()
            } else {
                false
            }
        })
        .unwrap_or(false);
    if removed {
        j.write_json(&config, &cfg)?;
        j.change(trf(CliKey::ChangeWbMcpRemoved, &[WB_MCP_KEY]));
    }
    Ok(())
}

pub fn install_workbuddy(dry_run: bool) -> Result<Value, String> {
    let plugins_dir = home_dir()?.join(".workbuddy").join("plugins");
    let registry = plugins_dir.join("installed_plugins.json");
    ensure_exists(&registry, tr(CliKey::HintWorkbuddyRegistry))?;
    let known = plugins_dir.join("known_marketplaces.json");
    ensure_exists(&known, tr(CliKey::HintWorkbuddyKnown))?;
    let settings = home_dir()?.join(".workbuddy").join("settings.json");

    let market = wb_market_root()?;
    let plugin_root = market.join("plugins").join(WB_NAME);

    let mut j = Journal::new("workbuddy", dry_run);

    let marketplace =
        serde_json::to_string_pretty(&wb_marketplace()).map_err(|e| e.to_string())? + "\n";
    if j.write_owned_str(
        &market.join(".codebuddy-plugin").join("marketplace.json"),
        &marketplace,
    )? {
        j.change(tr(CliKey::ChangeWbMarket));
    }

    let manifest = serde_json::to_string_pretty(&wb_manifest()).map_err(|e| e.to_string())? + "\n";
    let hooks = serde_json::to_string_pretty(&wb_hooks()).map_err(|e| e.to_string())? + "\n";
    if j.write_owned_str(
        &plugin_root.join(".codebuddy-plugin").join("plugin.json"),
        &manifest,
    )? {
        j.change(tr(CliKey::ChangeWbManifest));
    }
    if j.write_owned_str(&plugin_root.join("hooks").join("hooks.json"), &hooks)? {
        j.change(tr(CliKey::ChangeWbHooks));
    }
    if j.install_cli(&plugin_root)? {
        j.change(trf(
            CliKey::ChangeCopyTo,
            &[
                paths::cli_exe_name(),
                &plugin_root
                    .join(paths::cli_exe_name())
                    .display()
                    .to_string(),
            ],
        ));
    }

    let skill_target = wb_skill_dir()?.join(WB_SKILL_NAME).join("SKILL.md");
    if j.write_owned_str(&skill_target, crate::skill_markdown())? {
        j.change(trf(
            CliKey::ChangeSkillWritten,
            &[WB_SKILL_NAME, "~/.workbuddy/skills"],
        ));
    }
    wb_register_mcp(&mut j)?;

    let mut known_value = read_json(&known)?;
    let root = known_value
        .as_object_mut()
        .ok_or_else(|| trf(CliKey::ErrTopLevelNotObject, &["known_marketplaces.json"]))?;
    let market_path = market.to_string_lossy().to_string();
    root.insert(
        WB_MARKET.to_string(),
        json!({
            "manifestName": WB_MARKET,
            "type": "directory",
            "source": { "source": "directory", "path": market_path },
            "installLocation": market_path,
            "description": "AgentBell 托管本地插件市场",
            "lastUpdated": now_iso(),
            "autoUpdate": false,
        }),
    );
    j.write_json(&known, &known_value)?;
    j.change(trf(CliKey::ChangeWbMarketRegistered, &[WB_MARKET]));

    let mut registry_value = read_json(&registry)?;
    let plugins = plugins_object(&mut registry_value, &registry)?;
    if remove_plugin_key(plugins, WB_KEY) {
        j.change(tr(CliKey::ChangeWbReplacedEntry));
    }
    let installed_at = now_iso();
    plugins.insert(
        WB_KEY.to_string(),
        json!([{
            "scope": "user",
            "installPath": plugin_root.to_string_lossy(),
            "version": VERSION,
            "installedAt": installed_at,
            "lastUpdated": installed_at,
        }]),
    );
    j.write_json(&registry, &registry_value)?;
    j.change(trf(
        CliKey::ChangeRegistryRegistered,
        &["installed_plugins.json", WB_KEY],
    ));
    enable_plugin_in_settings(&settings, WB_KEY, &mut j)?;

    Ok(j.finish())
}

pub fn uninstall_workbuddy(dry_run: bool) -> Result<Value, String> {
    let plugins_dir = home_dir()?.join(".workbuddy").join("plugins");
    let registry = plugins_dir.join("installed_plugins.json");
    let known = plugins_dir.join("known_marketplaces.json");
    let settings = home_dir()?.join(".workbuddy").join("settings.json");
    let market = wb_market_root()?;

    let mut j = Journal::new_without_backup("workbuddy", dry_run);
    restore_note("workbuddy", dry_run, &mut j);
    if registry.exists() {
        let mut registry_value = read_json(&registry)?;
        let plugins = plugins_object(&mut registry_value, &registry)?;
        if remove_plugin_key(plugins, WB_KEY) && j.write_json(&registry, &registry_value)? {
            j.change(trf(
                CliKey::ChangeRegistryRemoved,
                &["installed_plugins.json", WB_KEY],
            ));
        }
    }

    if known.exists() {
        let mut known_value = read_json(&known)?;
        if let Some(root) = known_value.as_object_mut() {
            if root.remove(WB_MARKET).is_some() && j.write_json(&known, &known_value)? {
                j.change(trf(
                    CliKey::ChangeRegistryRemoved,
                    &["known_marketplaces.json", WB_MARKET],
                ));
            }
        }
    }

    disable_plugin_in_settings(&settings, WB_KEY, &mut j)?;
    wb_unregister_mcp(&mut j)?;
    let skill_dir = wb_skill_dir()?.join(WB_SKILL_NAME);
    if j.remove_dir(&skill_dir)? {
        j.change(trf(
            CliKey::ChangeDeletedSkillPath,
            &[&format!("~/.workbuddy/skills/{WB_SKILL_NAME}")],
        ));
    }
    if j.remove_dir(&market)? {
        j.change(tr(CliKey::ChangeDeletedWbMarketDir));
    }
    Ok(j.finish())
}

/* ---------------- Codex ---------------- */

fn codex_market_root() -> PathBuf {
    paths::data_dir().join("marketplaces").join("codex")
}

#[cfg(test)]
mod codex_tests {
    use super::*;

    #[test]
    fn codex_marketplace_uses_supported_authentication_policy() {
        let marketplace = codex_marketplace();
        let authentication = marketplace["plugins"][0]["policy"].get("authentication");
        assert!(matches!(
            authentication.and_then(Value::as_str),
            None | Some("ON_INSTALL" | "ON_USE")
        ));
    }

    #[test]
    fn codex_managed_block_preserves_unrelated_configuration() {
        let original =
            "notify = [\"existing-notifier\"]\n\n[projects.example]\ntrust_level = \"trusted\"\n";
        let configured = format!("{original}\n{}", codex_block(Path::new("market")));
        let (stripped, removed) = strip_codex_block(&configured);
        assert!(removed);
        assert_eq!(stripped.trim_end(), original.trim_end());
    }
}

fn codex_marketplace() -> Value {
    json!({
        "name": CODEX_MARKET,
        "interface": { "displayName": "AgentBell Local" },
        "plugins": [{
            "name": CODEX_NAME,
            "source": { "source": "local", "path": "./plugins/agentbell" },
            "policy": { "installation": "AVAILABLE" },
            "category": "Productivity",
        }],
    })
}

fn codex_manifest() -> Value {
    json!({
        "name": CODEX_NAME,
        "version": VERSION,
        "description": "AgentBell：把 Codex 的完成/审批事件转发给本地强提醒守护进程。",
        "author": { "name": "AgentBell" },
        "hooks": "./hooks/hooks.json",
    })
}

fn codex_hook(event: &str) -> Value {
    json!({
        "type": "command",
        "command": format!("\"${{CLAUDE_PLUGIN_ROOT}}/{}\" hook --agent codex --event {event} --managed-by agentbell", paths::cli_exe_name()),
        "timeout": 5,
        "statusMessage": "AgentBell",
    })
}

fn codex_hooks() -> Value {
    json!({
        "hooks": {
            "UserPromptSubmit": [{ "hooks": [codex_hook("prompt")] }],
            "Stop": [{ "hooks": [codex_hook("stop")] }],
            "PermissionRequest": [{ "hooks": [codex_hook("permission")] }],
        }
    })
}

fn toml_string(path: &Path) -> String {
    toml::Value::String(path.to_string_lossy().into_owned()).to_string()
}

/// 检测 config.toml 里用户是否已配置 notify 通知程序。notify 是单槽位字段
/// （只能放一个程序，放不下第二个），AgentBell 不占用它：改走插件 hooks
/// 转发，与用户 notify 并存——等效于链式转发，原通知照常触发。
fn detect_codex_notify(raw: &str) -> bool {
    raw.parse::<toml::Value>()
        .ok()
        .and_then(|cfg| {
            cfg.get("notify").map(|n| match n {
                toml::Value::Array(a) => !a.is_empty(),
                toml::Value::String(s) => !s.is_empty(),
                _ => false,
            })
        })
        .unwrap_or(false)
}

fn codex_block(market: &Path) -> String {
    format!(
        "{BEGIN}\n[marketplaces.{CODEX_MARKET}]\nsource_type = \"local\"\nsource = {source}\n\n[plugins.\"{CODEX_KEY}\"]\nenabled = true\n{END}\n",
        source = toml_string(market),
    )
}

/// 按整行匹配托管标记，剥离托管段落；返回(新文本, 是否移除)。
fn strip_codex_block(text: &str) -> (String, bool) {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let Some(begin_idx) = lines.iter().position(|line| line.trim() == BEGIN) else {
        return (text.to_string(), false);
    };
    let Some(end_rel) = lines[begin_idx + 1..]
        .iter()
        .position(|line| line.trim() == END)
    else {
        return (text.to_string(), false);
    };
    let end_idx = begin_idx + 1 + end_rel;
    let before: String = lines[..begin_idx].concat();
    let after: String = lines[end_idx + 1..].concat();
    let mut out = before.trim_end_matches(['\r', '\n']).to_string();
    let rest = after.trim_start_matches(['\r', '\n']);
    out.push('\n');
    if !rest.is_empty() {
        out.push('\n');
        out.push_str(rest);
    }
    (out, true)
}

fn codex_config_path() -> Result<PathBuf, String> {
    let path = crate::codex_health::config_path()?;
    ensure_exists(&path, tr(CliKey::HintCodexConfig))?;
    Ok(path)
}

pub fn install_codex(dry_run: bool) -> Result<Value, String> {
    let config = codex_config_path()?;
    let market = codex_market_root();
    let plugin_root = market.join("plugins").join(CODEX_NAME);

    let mut j = Journal::new("codex", dry_run);

    let marketplace =
        serde_json::to_string_pretty(&codex_marketplace()).map_err(|e| e.to_string())? + "\n";
    if j.write_owned_str(
        &market
            .join(".agents")
            .join("plugins")
            .join("marketplace.json"),
        &marketplace,
    )? {
        j.change(tr(CliKey::ChangeCodexMarket));
    }

    let manifest =
        serde_json::to_string_pretty(&codex_manifest()).map_err(|e| e.to_string())? + "\n";
    let hooks = serde_json::to_string_pretty(&codex_hooks()).map_err(|e| e.to_string())? + "\n";
    if j.write_owned_str(
        &plugin_root.join(".codex-plugin").join("plugin.json"),
        &manifest,
    )? {
        j.change(tr(CliKey::ChangeCodexManifest));
    }
    if j.write_owned_str(&plugin_root.join("hooks").join("hooks.json"), &hooks)? {
        j.change(tr(CliKey::ChangeCodexHooks));
    }
    let cli = cli_source()?;
    if j.install_cli_from(&plugin_root, &cli)? {
        j.change(trf(
            CliKey::ChangeCopyTo,
            &[
                paths::cli_exe_name(),
                &plugin_root
                    .join(paths::cli_exe_name())
                    .display()
                    .to_string(),
            ],
        ));
    }

    let raw = agentbell_core::util::read_bounded_string(&config, MAX_CONFIG_READ_BYTES)
        .map_err(|e| e.to_string())?;
    if detect_codex_notify(&raw) {
        j.change(tr(CliKey::ChangeCodexNotifyKept));
    }
    let (stripped, replaced) = strip_codex_block(&raw);
    if let Ok(parsed) = toml::from_str::<toml::Value>(&stripped) {
        let dup_market = parsed
            .get("marketplaces")
            .and_then(|m| m.get(CODEX_MARKET))
            .is_some();
        let dup_plugin = parsed
            .get("plugins")
            .and_then(|p| p.get(CODEX_KEY))
            .is_some();
        if dup_market || dup_plugin {
            return Err(trf(
                CliKey::ErrTomlUnparseable,
                &[&config.display().to_string()],
            ));
        }
    }
    let mut next = stripped.trim_end_matches(['\r', '\n']).to_string();
    next.push_str("\n\n");
    next.push_str(&codex_block(&market));
    // 落盘前校验最终 TOML 语法合法，绝不写坏用户 config.toml。
    toml::from_str::<toml::Value>(&next)
        .map_err(|_| trf(CliKey::ErrTomlUnparseable, &[&config.display().to_string()]))?;
    if j.write_str(&config, &next)? {
        j.change(if replaced {
            tr(CliKey::ChangeCodexBlockReplaced).to_string()
        } else {
            tr(CliKey::ChangeCodexBlockAppended).to_string()
        });
    }
    j.change(tr(CliKey::ChangeCodexUntouched));
    let mut result = j.finish();
    result["action"] = json!(tr(CliKey::ActionCodexInstall));
    result["runtime_verified"] = json!(false);
    Ok(result)
}

pub fn uninstall_codex(dry_run: bool) -> Result<Value, String> {
    let config = crate::codex_health::config_path()?;
    let market = codex_market_root();

    let mut j = Journal::new_without_backup("codex", dry_run);
    restore_note("codex", dry_run, &mut j);
    if config.exists() {
        let raw = agentbell_core::util::read_bounded_string(&config, MAX_CONFIG_READ_BYTES)
            .map_err(|e| e.to_string())?;
        let (stripped, removed) = strip_codex_block(&raw);
        if removed {
            toml::from_str::<toml::Value>(&stripped)
                .map_err(|_| trf(CliKey::ErrTomlUnparseable, &[&config.display().to_string()]))?;
            if j.write_str(&config, &stripped)? {
                j.change(tr(CliKey::ChangeCodexBlockRemoved));
            }
        } else {
            j.change(tr(CliKey::ChangeCodexBlockMissing));
        }
    }
    if j.remove_dir(&market)? {
        j.change(tr(CliKey::ChangeDeletedCodexMarketDir));
    }
    Ok(j.finish())
}

/* ---------------- DSH（DeepSeek Harness） ---------------- */

/// 插件用到的 Cordis 事件与 API 在 0.2.2-rc.3 这套类型上确证；低于它的版本
/// 可能没有 agents 服务，装上去也只会 pending，因此声明下限。
const DSH_ENGINE: &str = ">=0.2.2-rc.3";

/// DSH 的家目录：显式设置了非空 DSH_HOME 时必须存在（不静默退回默认目录），否则 ~/.dsh。
fn dsh_home() -> Result<PathBuf, String> {
    if let Some(raw) = std::env::var_os("DSH_HOME") {
        let dir = PathBuf::from(raw);
        if !dir.as_os_str().is_empty() {
            ensure_exists(&dir, tr(CliKey::HintDsh))?;
            return Ok(dir);
        }
    }
    let dir = home_dir()?.join(".dsh");
    ensure_exists(&dir, tr(CliKey::HintDsh))?;
    Ok(dir)
}

fn dsh_profile_dir(home: &Path, name: &str) -> PathBuf {
    home.join("profiles").join(name)
}

/// 可用 profile：profiles/<名字>/package.json 存在才算构建完成。
fn dsh_profiles(home: &Path) -> Vec<String> {
    let dir = home.join("profiles");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .filter(|entry| entry.path().join("package.json").is_file())
                .filter_map(|entry| entry.file_name().to_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// 桌面端记住的当前 profile：<应用数据>/dsh-tauri/.store.dat 的
/// setting.active_profile。桌面端启动 harness 时会带上 --profile。
fn dsh_desktop_store() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let base = std::env::var_os("APPDATA").map(PathBuf::from)?;
        let store = base.join("dsh-tauri").join(".store.dat");
        store.is_file().then_some(store)
    }
    #[cfg(not(windows))]
    {
        let home = home_dir().ok()?;
        #[cfg(target_os = "macos")]
        let candidates = vec![
            home.join("Library")
                .join("Application Support")
                .join("dsh-tauri"),
            home.join(".config").join("dsh-tauri"),
        ];
        #[cfg(all(unix, not(target_os = "macos")))]
        let candidates = vec![
            home.join(".config").join("dsh-tauri"),
            home.join(".local").join("share").join("dsh-tauri"),
        ];
        candidates
            .into_iter()
            .map(|dir| dir.join(".store.dat"))
            .find(|store| store.is_file())
    }
}

fn dsh_store_profile(store: &Path) -> Option<String> {
    let cfg = read_json(store).ok()?;
    cfg.get("setting")
        .and_then(|s| s.get("active_profile"))
        .and_then(|p| p.as_str())
        .map(|p| p.to_string())
        .filter(|p| !p.is_empty())
}

/// 选 profile：显式指定 > 桌面端记录 > 最近改动的那个 > 唯一。
///
/// 早先写死优先 tauri，但桌面端实际跑的可能是 core-021 这类自建 profile，
/// 装错 profile 等于没装（插件不会加载）。
fn dsh_pick_profile(home: &Path, requested: Option<&str>) -> Result<String, String> {
    let names = dsh_profiles(home);
    if names.is_empty() {
        return Err(trf(
            CliKey::ErrNoDshProfile,
            &[&home.join("profiles").display().to_string()],
        ));
    }
    if let Some(wanted) = requested {
        if names.iter().any(|n| n == wanted) {
            return Ok(wanted.to_string());
        }
        return Err(trf(
            CliKey::ErrDshProfileNotFound,
            &[wanted, &names.join(" / ")],
        ));
    }
    if let Some(store) = dsh_desktop_store() {
        if let Some(active) = dsh_store_profile(&store) {
            if names.iter().any(|n| n == &active) {
                return Ok(active);
            }
        }
    }
    // 兜底：取最近改动过的 profile——用户刚用过的那个通常就是它。
    let newest = names
        .iter()
        .filter_map(|name| {
            let manifest = dsh_profile_dir(home, name).join("package.json");
            let modified = std::fs::metadata(&manifest).ok()?.modified().ok()?;
            Some((modified, name.clone()))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, name)| name);
    Ok(newest.unwrap_or_else(|| names[0].clone()))
}

/// 官方插件入口 dsh：优先环境变量 DSH_CLI，其次随桌面端安装的 shim，最后 PATH。
fn dsh_cli() -> Option<PathBuf> {
    if let Some(raw) = std::env::var_os("DSH_CLI") {
        let path = PathBuf::from(raw);
        if path.is_file() {
            return Some(path);
        }
    }
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            let bin = local.join("deepseek-harness").join("bin");
            for name in ["dsh.exe", "dsh.cmd", "dsh.bat"] {
                let candidate = bin.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .flat_map(|dir| {
                [
                    dir.join("dsh.exe"),
                    dir.join("dsh.cmd"),
                    dir.join("dsh.bat"),
                ]
            })
            .find(|candidate| candidate.is_file())
    }
    #[cfg(not(windows))]
    {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .map(|dir| dir.join("dsh"))
            .find(|candidate| candidate.is_file())
    }
}

/// 插件包清单。
///
/// 与最初版本的差别（每一条都会让插件「装上了但不生效」）：
/// - dsh.bundle.patch 是官方安装器识别「这是一层补丁」的唯一标记，缺了它
///   dsh plugin add 只把包装成普通依赖，不会写进 dsh.profile.bundles；
/// - engines.dsh 声明最低 Harness 版本；peerDependencies 指向 dsh-* 会被
///   兼容性闸门判为不匹配并静默禁用，这里不用；
/// - 入口从包里自带的 cordis.patch.yml 插入，不需要改 profile 的 YAML。
fn dsh_package() -> Value {
    json!({
        "name": DSH_PKG,
        "version": VERSION,
        "private": true,
        "type": "module",
        "main": "./lib/index.js",
        "exports": { ".": "./lib/index.js" },
        "engines": { "dsh": DSH_ENGINE },
        "dsh": { "bundle": { "patch": "./cordis.patch.yml" } },
    })
}

/// 包内补丁层：把插件插进 Cordis 加载器。id 是加载器回写运行时变更用的键，必须唯一。
fn dsh_bundle_patch() -> String {
    format!(
        "# AgentBell：把提醒插件挂进 DSH 的 Cordis 加载器。\n- insert:\n    - id: agentbell\n      name: {DSH_PKG}\n"
    )
}

/// 插件入口：把 DSH 的「一轮结束」与「等待审批」转成 AgentBell 事件。
///
/// 几处与 DSH 类型定义对齐的细节：
/// - 注入的服务名是 agents（复数），写 agent 会让插件永远 pending；
/// - 会话 ID 就是 agent.id（类型上是 SessionId），与 ~/.dsh/sessions 的目录同名；
/// - 工作目录在 agent.session.header.cwd，agent.cwd 不存在；
/// - approval/request 是 waterfall，必须把 next() 的返回值接下去，
///   否则审批会被归一成 unavailable（等于替用户拒绝）。
fn dsh_index_js(cli: &Path) -> String {
    let cli = serde_json::to_string(&forward_slash(cli)).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"import {{ spawn }} from 'node:child_process'

const CLI = {cli}
const AGENT = 'dsh'

function notify(event, payload) {{
  try {{
    const child = spawn(CLI, ['hook', '--agent', AGENT, '--event', event, '--managed-by', 'agentbell'], {{
      stdio: ['pipe', 'ignore', 'ignore'],
      windowsHide: true,
      detached: true,
    }})
    child.on('error', () => {{}})
    child.stdin.on('error', () => {{}})
    child.stdin.end(JSON.stringify(payload ?? {{}}))
    child.unref()
  }} catch {{}}
}}

// 审批文案在 DSH 里是 {{ en, zh, ... }} 这类多语言对象，先取中文再退英文。
function pickText(value) {{
  if (typeof value === 'string') return value
  if (!value || typeof value !== 'object') return ''
  for (const key of ['zh', 'zh-CN', 'zh-Hans', 'en']) {{
    if (typeof value[key] === 'string' && value[key]) return value[key]
  }}
  for (const item of Object.values(value)) {{
    if (typeof item === 'string' && item) return item
  }}
  return ''
}}

function cwdOf(agent) {{
  return agent?.session?.header?.cwd
}}

export const name = '{pkg}'
export const inject = ['agents']

// 子代理（DSH 的 subagent）也会走 agent/turn-stopping，但它们不是用户直接对话的
// 那一条：一个任务可能并发派发好几个，逐条弹卡片只会变成噪音。会话头上有 origin
// 与 delegationDepth，缺字段时按顶层会话处理（宁可多提醒一次，也不漏掉）。
function isTopLevel(agent) {{
  const header = agent?.session?.header
  if (!header) return true
  if (header.origin === 'subagent') return false
  return !(typeof header.delegationDepth === 'number' && header.delegationDepth > 0)
}}

export function apply(ctx) {{
  // 状态与去重均按 agent.id 分开记，并限制容量防止长驻进程内存增长。
  const MAX_TRACKED = 512
  const lastStatusByAgent = new Map()
  const lastTurnByAgent = new Map()
  function setBounded(map, key, value) {{
    if (map.has(key)) map.delete(key)
    map.set(key, value)
    if (map.size > MAX_TRACKED) {{
      const oldest = map.keys().next().value
      map.delete(oldest)
    }}
  }}
  ctx.on('agent/status', ({{ agent, status }}) => {{
    setBounded(lastStatusByAgent, agent?.id ?? '', status)
  }})
  ctx.on('agent/turn-stopping', ({{ agent, turn }}) => {{
    const key = agent?.id ?? ''
    if (typeof turn === 'number') {{
      if (lastTurnByAgent.get(key) === turn) return
      setBounded(lastTurnByAgent, key, turn)
    }}
    if (!isTopLevel(agent)) return
    const status = lastStatusByAgent.get(key) ?? 'idle'
    notify('stop', {{ session_id: agent?.id, cwd: cwdOf(agent), status }})
  }})
  ctx.on('approval/request', (request, next) => {{
    notify('permission', {{
      session_id: request?.agent?.id,
      cwd: cwdOf(request?.agent),
      tool_name: request?.toolName,
      message: pickText(request?.displayReason) || pickText(request?.reason),
      // 审批理由的多语言原文原样带上，由命令行按界面语言挑一句；上面那句 message 留给旧版命令行用。
      message_i18n: [request?.displayReason ?? null, request?.reason ?? null],
    }})
    return next()
  }})
}}
"#,
        cli = cli,
        pkg = DSH_PKG,
    )
}

/// 语言标签的统一写法：不分大小写，下划线当连字符（zh_CN 与 zh-CN 视为同一种）。
fn normalize_language_tag(tag: &str) -> String {
    tag.trim().to_lowercase().replace('_', "-")
}

/// 一条理由里按给定的语言写法顺序取一句：字符串直接用；对象按顺序找对应的语言。
/// 先找写法完全对得上的，再找带地区后缀的（en 对 en-US、es 对 es-419）。
/// 语言写法给空时取对象里的第一句。空白内容不算。
fn text_for_preferences(value: &Value, preferences: &[&str]) -> Option<String> {
    let usable = |text: &str| (!text.trim().is_empty()).then(|| text.to_string());
    match value {
        Value::String(text) => usable(text),
        Value::Object(object) => {
            for loose in [false, true] {
                for wanted in preferences {
                    let wanted = normalize_language_tag(wanted);
                    let found = object.iter().find(|(name, _)| {
                        let tag = normalize_language_tag(name);
                        tag == wanted || (loose && tag.starts_with(&format!("{wanted}-")))
                    });
                    if let Some(text) = found.and_then(|(_, value)| value.as_str()).and_then(usable)
                    {
                        return Some(text);
                    }
                }
            }
            if preferences.is_empty() {
                return object
                    .values()
                    .find_map(|value| value.as_str().and_then(usable));
            }
            None
        }
        _ => None,
    }
}

/// 审批理由的多语言原文 → 按界面语言挑一句，挑不到返回 None。
///
/// DSH 给的每条理由可能是字符串，也可能是 `{ en, zh, … }` 这样的多语言对象；
/// 插件把它们原样放进 message_i18n（展示用的理由在前、原始理由在后）。
/// 先看展示用的理由、再看原始理由；同一条理由里按「当前界面的语言 → 中文 → 英文 → 第一句」挑。
pub(crate) fn pick_approval_text(values: &[Value], lang: Lang) -> Option<String> {
    let preferences: &[&str] = match lang {
        Lang::ZhCn => &["zh", "zh-cn", "zh-hans"],
        Lang::ZhTw => &["zh-tw", "zh-hant", "zh-hk"],
        Lang::En => &["en"],
        Lang::Ja => &["ja"],
        Lang::Es => &["es"],
    };
    values.iter().find_map(|value| {
        text_for_preferences(value, preferences)
            .or_else(|| text_for_preferences(value, &["zh", "zh-cn", "zh-hans", "en"]))
            .or_else(|| text_for_preferences(value, &[]))
    })
}

/// 把 DSH 审批理由换成界面语言的那一句，写回 message。
/// 插件没带原文或一句都挑不出时不动原样，返回 false。
pub(crate) fn apply_dsh_approval_language(payload: &mut Value, lang: Lang) -> bool {
    let Some(values) = payload
        .get("message_i18n")
        .and_then(|value| value.as_array())
        .cloned()
    else {
        return false;
    };
    match pick_approval_text(&values, lang) {
        Some(text) => {
            payload["message"] = Value::String(text);
            true
        }
        None => false,
    }
}

/// 跑一条外部命令并限时收集输出（并发双线程读取，各上限 1 MiB，避免管道写满死锁）：
/// pnpm 卡住时不能让 agentbell-cli 一起挂住，超时时结束整棵子进程树。
fn run_command_bounded(
    program: &Path,
    args: &[&str],
    timeout: std::time::Duration,
) -> Result<String, String> {
    use std::io::Read;
    const MAX_OUT_BYTES: u64 = 1024 * 1024;
    let is_cmd_script = cfg!(windows)
        && program
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| matches!(e.to_ascii_lowercase().as_str(), "cmd" | "bat"))
            .unwrap_or(false);
    let mut command = if is_cmd_script {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut command = std::process::Command::new("cmd");
            let prog = program.to_string_lossy();
            let mut line = if prog.contains(' ') {
                format!("\"{prog}\"")
            } else {
                prog.into_owned()
            };
            for arg in args {
                line.push(' ');
                if arg.contains(' ') {
                    line.push('"');
                    line.push_str(arg);
                    line.push('"');
                } else {
                    line.push_str(arg);
                }
            }
            command.raw_arg("/C").raw_arg(format!("\"{line}\""));
            command.creation_flags(0x0800_0000);
            command
        }
        #[cfg(not(windows))]
        {
            let mut command = std::process::Command::new(program);
            command.args(args);
            command
        }
    } else {
        let mut command = std::process::Command::new(program);
        command.args(args);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        command
    };
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn().map_err(|error| {
        trf(
            CliKey::ErrStartProgramFailed,
            &[&program.display().to_string(), &error.to_string()],
        )
    })?;
    let stdout_handle = child.stdout.take().map(|pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.take(MAX_OUT_BYTES).read_to_end(&mut buf);
            buf
        })
    });
    let stderr_handle = child.stderr.take().map(|pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.take(MAX_OUT_BYTES).read_to_end(&mut buf);
            buf
        })
    });
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if started.elapsed() > timeout {
                    #[cfg(windows)]
                    {
                        use std::os::windows::process::CommandExt;
                        let pid = child.id().to_string();
                        let _ = std::process::Command::new("taskkill")
                            .args(["/F", "/T", "/PID", &pid])
                            .creation_flags(0x0800_0000)
                            .output();
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(trf(
                        CliKey::ErrProgramTimeout,
                        &[
                            &program.display().to_string(),
                            &timeout.as_secs().to_string(),
                        ],
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(error) => {
                return Err(trf(
                    CliKey::ErrWaitProgramFailed,
                    &[&program.display().to_string(), &error.to_string()],
                ))
            }
        }
    };
    let stdout_bytes = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr_bytes = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stdout = String::from_utf8_lossy(&stdout_bytes).trim().to_string();
    let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
    if status.success() {
        Ok(if stdout.is_empty() { stderr } else { stdout })
    } else {
        Err(if stderr.is_empty() { stdout } else { stderr })
    }
}

/// 走官方 dsh plugin --profile <p> add <spec>：它转发给 profile 里的 pnpm，
/// 成功后会把声明了 dsh.bundle.patch 的包自动追加进 dsh.profile.bundles。
fn dsh_plugin(profile: &str, verb: &str, spec: &str) -> Result<String, String> {
    let cli = dsh_cli().ok_or_else(|| tr(CliKey::ErrDshCliNotFound).to_string())?;
    let args = ["plugin", "--profile", profile, verb, spec];
    run_command_bounded(&cli, &args, std::time::Duration::from_secs(180))
}

pub fn install_dsh(dry_run: bool, profile: Option<&str>) -> Result<Value, String> {
    let home = dsh_home()?;
    let profile_name = dsh_pick_profile(&home, profile)?;
    let root = paths::data_dir().join("plugins").join("dsh");
    let cli = cli_source()?;

    let mut j = Journal::new("dsh", dry_run);

    let package = serde_json::to_string_pretty(&dsh_package()).map_err(|e| e.to_string())? + "\n";
    let c1 = j.write_owned_str(&root.join("package.json"), &package)?;
    let c2 = j.write_owned_str(&root.join("cordis.patch.yml"), &dsh_bundle_patch())?;
    let c3 = j.write_owned_str(&root.join("lib").join("index.js"), &dsh_index_js(&cli))?;
    if c1 || c2 || c3 {
        j.change(tr(CliKey::ChangeDshPackage));
    }

    let spec = format!("link:{}", forward_slash(&root));
    let display_cmd = format!("dsh plugin --profile {profile_name} add \"{spec}\"");
    let mut installed = false;
    let mut failure = None;
    if dry_run {
        j.change(trf(CliKey::ChangeDshWillRun, &[&display_cmd]));
    } else if dsh_cli().is_some() {
        match dsh_plugin(&profile_name, "add", &spec) {
            Ok(output) => {
                installed = true;
                let tail = output.lines().last().unwrap_or_default().to_string();
                j.change(if tail.is_empty() {
                    trf(CliKey::ChangeCommandOk, &[&display_cmd])
                } else {
                    trf(CliKey::ChangeDshAddOkWithTail, &[&display_cmd, &tail])
                });
            }
            Err(error) => {
                failure = Some(error.clone());
                j.change(trf(CliKey::ErrDshAddFailed, &[&error]));
            }
        }
    } else {
        failure = Some(tr(CliKey::ErrDshCliMissing).to_string());
    }

    if !dry_run && !installed {
        let msg = failure.unwrap_or_else(|| tr(CliKey::ErrDshCliMissing).to_string());
        return Err(format!(
            "{msg}\n{}",
            trf(CliKey::ActionDshRunManually, &[&display_cmd])
        ));
    }

    let mut result = j.finish();
    result["profile"] = json!(profile_name);
    result["registered"] = json!(installed);
    result["runtime_verified"] = json!(false);
    if dry_run {
        result["action"] = json!(tr(CliKey::ActionDshDryRunInstall));
        return Ok(result);
    }
    result["action"] = json!(tr(CliKey::ActionDshRestart));
    Ok(result)
}

pub fn uninstall_dsh(dry_run: bool, profile: Option<&str>) -> Result<Value, String> {
    // 卸载要能收拾残局：DSH 没装、profile 全没了，也要把自己生成的插件包删掉，
    // 不能因为「找不到 profile」就直接报错退出。
    let profile_name = dsh_home()
        .ok()
        .and_then(|home| dsh_pick_profile(&home, profile).ok());
    let root = paths::data_dir().join("plugins").join("dsh");

    let mut j = Journal::new_without_backup("dsh", dry_run);
    restore_note("dsh", dry_run, &mut j);

    let Some(profile_name) = profile_name else {
        if j.remove_dir(&root)? {
            j.change(tr(CliKey::ChangeDeletedDshPackage));
        }
        let mut result = j.finish();
        result["profile"] = Value::Null;
        result["action"] = json!(tr(CliKey::ActionDshNoProfileCleaned));
        return Ok(result);
    };

    let remove_cmd = format!("dsh plugin --profile {profile_name} remove {DSH_PKG}");
    let mut removed = false;
    if dry_run {
        j.change(trf(CliKey::ChangeDshWillRun, &[&remove_cmd]));
    } else if dsh_cli().is_some() {
        match dsh_plugin(&profile_name, "remove", DSH_PKG) {
            Ok(_) => {
                removed = true;
                j.change(trf(CliKey::ChangeCommandOk, &[&remove_cmd]));
            }
            Err(error) => j.change(trf(CliKey::ErrDshRemoveFailed, &[&error])),
        }
    }

    // 只有 dry-run 或已成功从 profile 解除登记时才删除本地插件目录，避免留下悬空链接。
    let still_linked = !dry_run
        && !removed
        && dsh_home()
            .ok()
            .map(|home| {
                dsh_profile_dir(&home, &profile_name)
                    .join("node_modules")
                    .join(DSH_PKG)
                    .exists()
            })
            .unwrap_or(false);
    if !still_linked && j.remove_dir(&root)? {
        j.change(tr(CliKey::ChangeDeletedDshPackage));
    }

    let mut result = j.finish();
    result["profile"] = json!(profile_name);
    if dry_run {
        result["action"] = json!(tr(CliKey::ActionDshDryRunUninstall));
        return Ok(result);
    }
    if !removed {
        result["action"] = json!(trf(CliKey::ActionDshRemoveManually, &[&remove_cmd]));
        if still_linked {
            result["ok"] = json!(false);
        }
    }
    Ok(result)
}

/// 自检：插件包是否合规、目标 profile 是否真的登记并链接了它。
///
/// 只读本地文件，不证明宿主已经加载插件——真正的验证是重启 DSH 后看到卡片。
pub fn dsh_health() -> Value {
    let home = match dsh_home() {
        Ok(home) => home,
        Err(error) => {
            return json!({
                "item": trf(CliKey::ItemAgentIntegration, &["DSH"]),
                "status": "warn",
                "detail": error,
                "fix": tr(CliKey::FixInstallDshFirst),
            })
        }
    };
    let root = paths::data_dir().join("plugins").join("dsh");
    let patch_ok = root.join("cordis.patch.yml").is_file();
    let package_ok = patch_ok
        && agentbell_core::util::read_bounded_string(
            &root.join("package.json"),
            MAX_CONFIG_READ_BYTES,
        )
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .map(|package| {
            package
                .get("dsh")
                .and_then(|d| d.get("bundle"))
                .and_then(|b| b.get("patch"))
                .is_some()
        })
        .unwrap_or(false);

    let profile = dsh_pick_profile(&home, None).ok();
    let profile_dir = profile.as_deref().map(|name| dsh_profile_dir(&home, name));
    let profile_cfg = profile_dir
        .as_ref()
        .and_then(|dir| read_json(&dir.join("package.json")).ok());
    let registered = profile_cfg
        .as_ref()
        .map(|cfg| {
            let dependency = cfg
                .get("dependencies")
                .and_then(|d| d.get(DSH_PKG))
                .is_some();
            let bundled = cfg
                .get("dsh")
                .and_then(|d| d.get("profile"))
                .and_then(|p| p.get("bundles"))
                .and_then(|b| b.as_array())
                .map(|list| list.iter().any(|v| v.as_str() == Some(DSH_PKG)))
                .unwrap_or(false);
            dependency && bundled
        })
        .unwrap_or(false);
    let linked = profile_dir
        .as_ref()
        .map(|dir| dir.join("node_modules").join(DSH_PKG).exists())
        .unwrap_or(false);
    let index_js = agentbell_core::util::read_bounded_string(
        &root.join("lib").join("index.js"),
        MAX_CONFIG_READ_BYTES,
    )
    .unwrap_or_default();
    let approval_i18n_ok = index_js.contains("message_i18n");
    let cli_ok = index_js
        .lines()
        .find_map(|line| line.trim().strip_prefix("const CLI = "))
        .and_then(|v| serde_json::from_str::<String>(v).ok())
        .map(|p| Path::new(&p).is_file())
        .unwrap_or(false);

    let detail = match (&profile, package_ok, registered, linked) {
        (Some(name), true, true, true) => {
            let registered = trf(CliKey::HealthDshRegistered, &[name, DSH_PKG]);
            if approval_i18n_ok {
                registered
            } else {
                format!("{registered}{}", tr(CliKey::HealthDshOldPluginSuffix))
            }
        }
        (Some(name), _, _, _) => trf(
            CliKey::HealthDshProfile,
            &[
                name,
                if package_ok {
                    tr(CliKey::WordCompliant)
                } else {
                    tr(CliKey::WordPackageMissingPatch)
                },
                if registered {
                    tr(CliKey::WordYes)
                } else {
                    tr(CliKey::WordNo)
                },
                if linked {
                    tr(CliKey::WordYes)
                } else {
                    tr(CliKey::WordNo)
                },
                &root.display().to_string(),
            ],
        ),
        (None, _, _, _) => trf(CliKey::HealthDshNoProfile, &[&root.display().to_string()]),
    };
    let passed = package_ok && registered && linked && approval_i18n_ok && cli_ok;
    json!({
        "item": trf(CliKey::ItemAgentIntegration, &["DSH"]),
        "status": if passed { "pass" } else { "warn" },
        "detail": detail,
        "fix": if passed { String::new() } else { trf(CliKey::FixRunInstall, &["dsh"]) },
    })
}

#[cfg(test)]
mod dsh_tests {
    use super::*;

    #[test]
    fn dsh_package_declares_bundle_patch_and_engine() {
        // 缺 dsh.bundle.patch 时官方安装器只当普通依赖装，插件不会挂载。
        let package = dsh_package();
        assert_eq!(
            package
                .get("dsh")
                .and_then(|d| d.get("bundle"))
                .and_then(|b| b.get("patch"))
                .and_then(|p| p.as_str()),
            Some("./cordis.patch.yml")
        );
        assert_eq!(
            package
                .get("engines")
                .and_then(|e| e.get("dsh"))
                .and_then(|v| v.as_str()),
            Some(DSH_ENGINE)
        );
        // dsh-* 的 peerDependencies 会被兼容性闸门判死，不能再写回。
        assert!(package.get("peerDependencies").is_none());
    }

    #[test]
    fn dsh_bundle_patch_inserts_unique_entry() {
        let patch = dsh_bundle_patch();
        assert!(patch.contains("- insert:"));
        assert!(patch.contains("name: agentbell-dsh-plugin"));
        assert!(patch.contains("id: agentbell"));
    }

    #[test]
    fn dsh_entry_injects_agents_service_and_keeps_waterfall() {
        let js = dsh_index_js(Path::new("C:/tools/agentbell-cli.exe"));
        // 服务名是 agents（复数）；写 agent 会让插件永远 pending。
        assert!(js.contains("export const inject = ['agents']"));
        assert!(!js.contains("export const inject = ['agent']"));
        // 审批是 waterfall，必须把 next() 接下去。
        assert!(js.contains("return next()"));
        // 工作目录只在 session.header 上。
        assert!(js.contains("session?.header?.cwd"));
        // 多语言文案对象要转成字符串再上报。
        assert!(js.contains("pickText"));
        // 审批理由的各语言原文要原样带上，命令行才能按界面语言挑。
        assert!(
            js.contains("message_i18n: [request?.displayReason ?? null, request?.reason ?? null]")
        );
        // 子代理的结束不该逐条弹卡片；去重也要按会话分开记。
        assert!(js.contains("isTopLevel"));
        assert!(
            js.contains("header.origin === 'subagent'") || js.contains("origin === 'subagent'")
        );
        assert!(js.contains("lastTurnByAgent"));
    }

    /// 审批理由按界面语言挑：有当前语言就用当前语言，没有就退到中文、英文。
    #[test]
    fn approval_text_follows_interface_language() {
        let values = [
            json!({ "en": "Run the command?", "zh": "运行这条命令？", "zh-TW": "執行這個指令？" }),
            json!("raw reason"),
        ];
        let pick = |lang| pick_approval_text(&values, lang);
        assert_eq!(pick(Lang::ZhCn).as_deref(), Some("运行这条命令？"));
        assert_eq!(pick(Lang::ZhTw).as_deref(), Some("執行這個指令？"));
        assert_eq!(pick(Lang::En).as_deref(), Some("Run the command?"));
        // 没有日语、西班牙语：先退中文，再退英文，都不用动后面那条原始理由。
        assert_eq!(pick(Lang::Ja).as_deref(), Some("运行这条命令？"));
        assert_eq!(pick(Lang::Es).as_deref(), Some("运行这条命令？"));
        // 语言标签不分大小写、下划线与连字符等同。
        let values = [json!({ "JA_jp": "このコマンドを実行しますか？", "es-419": "¿Ejecutar?" })];
        assert_eq!(
            pick_approval_text(&values, Lang::Ja).as_deref(),
            Some("このコマンドを実行しますか？")
        );
        assert_eq!(
            pick_approval_text(&values, Lang::Es).as_deref(),
            Some("¿Ejecutar?")
        );
    }

    /// 展示理由挑不出时退到后面那条；一句都用不上时原来的 message 保持不动。
    #[test]
    fn approval_text_falls_back_then_leaves_message_alone() {
        let values = [json!({ "fr": "Lancer ?" }), Value::Null, json!("   ")];
        // 只有法语：退到对象里的第一句，总比空白强。
        assert_eq!(
            pick_approval_text(&values, Lang::En).as_deref(),
            Some("Lancer ?")
        );
        assert_eq!(
            pick_approval_text(&[Value::Null, json!("")], Lang::En),
            None
        );

        let mut payload = json!({
            "message": "运行这条命令？",
            "message_i18n": [{ "ja": "このコマンドを実行しますか？", "zh": "运行这条命令？" }],
        });
        assert!(apply_dsh_approval_language(&mut payload, Lang::Ja));
        assert_eq!(payload["message"], "このコマンドを実行しますか？");

        // 旧版插件不带原文：保持原样。
        let mut payload = json!({ "message": "保持原样" });
        assert!(!apply_dsh_approval_language(&mut payload, Lang::Ja));
        assert_eq!(payload["message"], "保持原样");

        // 原文一句都用不上：也保持原样。
        let mut payload = json!({ "message": "保持原样", "message_i18n": [null, "  "] });
        assert!(!apply_dsh_approval_language(&mut payload, Lang::En));
        assert_eq!(payload["message"], "保持原样");
    }

    #[test]
    fn dsh_store_profile_reads_active_profile() {
        let dir = std::env::temp_dir().join(format!("agentbell-dsh-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = dir.join(".store.dat");
        std::fs::write(&store, r#"{"setting":{"active_profile":"core-021"}}"#).unwrap();
        assert_eq!(dsh_store_profile(&store).as_deref(), Some("core-021"));
        std::fs::write(&store, r#"{"setting":{"active_profile":null}}"#).unwrap();
        assert_eq!(dsh_store_profile(&store), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod safety_net_tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("agentbell-safety-{}-{}", tag, uuid::Uuid::new_v4()))
    }

    #[test]
    fn backup_path_has_no_timestamp_so_repeat_installs_keep_only_latest() {
        let root = temp_root("path");
        let original = root.join("home").join("settings.json");
        // 不带时间戳：两次计算的备份路径相同，重复安装直接覆盖、不堆积。
        let first = agent_backup_dir_in(&root, "claudecode").join(backup_file_name(&original));
        let second = agent_backup_dir_in(&root, "claudecode").join(backup_file_name(&original));
        assert_eq!(first, second);
        // 不同助手的备份互不干扰。
        assert_ne!(
            agent_backup_dir_in(&root, "claudecode"),
            agent_backup_dir_in(&root, "trae")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn repeat_backup_preserves_original_preinstall_snapshot() {
        let root = temp_root("preserve");
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let original = home.join("config.json");
        std::fs::write(&original, "v1").unwrap();
        let first_backup = backup_into(&root, "zcode", &original).unwrap().unwrap();
        std::fs::write(&original, "v2").unwrap();
        let second_backup = backup_into(&root, "zcode", &original).unwrap().unwrap();

        let dir = agent_backup_dir_in(&root, "zcode");
        let files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy() != "manifest.json")
            .collect();
        assert_eq!(files.len(), 1, "重复备份只保留最初那份安装前快照");
        assert_eq!(first_backup, second_backup);
        assert_eq!(std::fs::read(&first_backup).unwrap(), b"v1");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn backup_then_restore_roundtrip_recovers_original_content() {
        let root = temp_root("roundtrip");
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let original = home.join("settings.json");
        std::fs::write(&original, r#"{"hooks":{"Stop":[]},"mine":true}"#).unwrap();

        backup_into(&root, "claudecode", &original)
            .unwrap()
            .unwrap();
        // 模拟安装改动：托管条目进来了。
        std::fs::write(&original, r#"{"hooks":{"Stop":[{"agentbell":true}]}}"#).unwrap();

        let report = restore_from(&root, "claudecode", false).unwrap();
        assert_eq!(report.restored.len(), 1);
        assert!(report.skipped.is_empty());
        assert_eq!(
            std::fs::read_to_string(&original).unwrap(),
            r#"{"hooks":{"Stop":[]},"mine":true}"#,
            "还原后应回到安装前内容"
        );
        assert!(
            !agent_backup_dir_in(&root, "claudecode").exists(),
            "还原成功后备份目录应清理，避免自检误报「还有备份可还原」"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn restore_without_backup_reports_empty() {
        let root = temp_root("empty");
        let report = restore_from(&root, "zcode", false).unwrap();
        assert!(report.restored.is_empty());
        assert!(report.skipped.is_empty());
    }

    #[test]
    fn restore_dry_run_only_reports_and_keeps_files() {
        let root = temp_root("dryrun");
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let original = home.join("hooks.json");
        std::fs::write(&original, "original").unwrap();
        backup_into(&root, "trae", &original).unwrap();
        std::fs::write(&original, "modified").unwrap();

        let report = restore_from(&root, "trae", true).unwrap();
        assert_eq!(report.restored.len(), 1);
        assert_eq!(
            std::fs::read_to_string(&original).unwrap(),
            "modified",
            "dry-run 不得改动原文件"
        );
        assert!(
            agent_backup_dir_in(&root, "trae")
                .join(backup_file_name(&original))
                .is_file(),
            "dry-run 不得删除备份"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn restore_skips_entry_whose_original_directory_is_gone() {
        let root = temp_root("gone");
        let home = root.join("gone-home");
        std::fs::create_dir_all(&home).unwrap();
        let original = home.join("settings.json");
        std::fs::write(&original, "v1").unwrap();
        backup_into(&root, "workbuddy", &original).unwrap();
        std::fs::remove_dir_all(&home).unwrap();

        let report = restore_from(&root, "workbuddy", false).unwrap();
        assert!(report.restored.is_empty());
        assert_eq!(report.skipped, vec![original.clone()]);
        // 备份保留：用户恢复目录后重跑卸载仍可还原。
        assert!(agent_backup_dir_in(&root, "workbuddy")
            .join(backup_file_name(&original))
            .is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_backup_file_is_a_hard_error_not_silent_skip() {
        let root = temp_root("missing");
        let mut entries = BTreeMap::new();
        entries.insert(
            "settings.json".to_string(),
            root.join("home")
                .join("settings.json")
                .to_string_lossy()
                .to_string(),
        );
        std::fs::create_dir_all(agent_backup_dir_in(&root, "codex")).unwrap();
        write_manifest_in(&root, "codex", &entries).unwrap();
        assert!(restore_from(&root, "codex", false).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn agentbell_generated_artifacts_are_not_backed_up() {
        let root = temp_root("owned");
        let generated = root.join("plugins").join("dsh").join("package.json");
        std::fs::create_dir_all(generated.parent().unwrap()).unwrap();
        std::fs::write(&generated, "{}").unwrap();
        assert!(owned_by(&root, &generated), "数据目录里的产物不需要备份");
        // 用户自己的助手配置在数据目录之外（这里用另一个临时目录代替）。
        let user_config = temp_root("userhome").join("settings.json");
        assert!(!owned_by(&root, &user_config));
        let _ = std::fs::remove_dir_all(&root);
    }

    fn fake_managed(entry: &Value) -> bool {
        entry
            .get("managed")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }

    #[test]
    fn count_user_hook_entries_ignores_managed_and_other_events() {
        let events = json!({
            "Stop": [
                { "managed": true },
                { "command": "my-own-notifier" },
                { "command": "another-user-hook" }
            ],
            "Notification": [{ "managed": true }],
            // 不在 watch 列表里的事件（用户自己的工具 hook）不计入。
            "PreToolUse": [{ "command": "untouched-user-hook" }]
        });
        assert_eq!(
            count_user_hook_entries(&events, &["Stop", "Notification"], fake_managed),
            2
        );
        assert_eq!(count_user_hook_entries(&events, &["Stop"], fake_managed), 2);
        assert_eq!(
            count_user_hook_entries(&events, &["Missing"], fake_managed),
            0
        );
        assert_eq!(
            count_user_hook_entries(&json!(null), &["Stop"], fake_managed),
            0
        );
    }

    #[test]
    fn detect_codex_notify_finds_user_notifier() {
        assert!(detect_codex_notify("notify = [\"my-notifier\"]\n"));
        assert!(detect_codex_notify("notify = \"old-style\"\n"));
        assert!(!detect_codex_notify("notify = []\n"));
        assert!(!detect_codex_notify("model = \"gpt\"\n"));
        assert!(!detect_codex_notify("这不是合法 TOML"));
    }

    #[test]
    fn read_json_rejects_oversized_file() {
        let dir = std::env::temp_dir().join(format!("agentbell-int-big-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.json");
        let big = format!(r#"{{"pad":"{}"}}"#, "x".repeat(4 * 1024 * 1024 + 64));
        std::fs::write(&path, big).unwrap();
        assert!(read_json(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_rejects_path_traversal_backup_entry_name() {
        let root = temp_root("traversal");
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let outside = root.join("outside.txt");
        std::fs::write(&outside, "secret").unwrap();
        let target = home.join("settings.json");

        std::fs::create_dir_all(agent_backup_dir_in(&root, "codex")).unwrap();
        let mut entries = BTreeMap::new();
        entries.insert(
            "../outside.txt".to_string(),
            target.to_string_lossy().to_string(),
        );
        write_manifest_in(&root, "codex", &entries).unwrap();
        assert!(restore_from(&root, "codex", false).is_err());
        assert!(!target.exists());

        entries.clear();
        entries.insert(
            "sub/nested.json".to_string(),
            target.to_string_lossy().to_string(),
        );
        write_manifest_in(&root, "codex", &entries).unwrap();
        assert!(restore_from(&root, "codex", false).is_err());
        assert!(!target.exists());

        let _ = std::fs::remove_dir_all(&root);
    }
}
