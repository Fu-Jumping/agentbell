use agentbell_core::{paths, VERSION};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

const BEGIN: &str = "# agentbell:managed:begin";
const END: &str = "# agentbell:managed:end";

const QODER_KEY: &str = "agentbell@local";
const QODER_NAME: &str = "agentbell";

const WB_MARKET: &str = "agentbell-local";
const WB_NAME: &str = "agentbell";
const WB_KEY: &str = "agentbell@agentbell-local";

const CODEX_MARKET: &str = "agentbell-local";
const CODEX_NAME: &str = "agentbell";
const CODEX_KEY: &str = "agentbell@agentbell-local";

const DSH_PKG: &str = "agentbell-dsh-plugin";

/// 收集一次接入/卸载要落盘的路径、语义变更与备份，dry-run 时只记录不执行。
struct Journal {
    dry_run: bool,
    agent: &'static str,
    paths: Vec<String>,
    changes: Vec<String>,
    backups: Vec<String>,
    experimental: bool,
    cli_source: Option<String>,
}

impl Journal {
    fn new(agent: &'static str, dry_run: bool) -> Self {
        Self {
            dry_run,
            agent,
            paths: Vec::new(),
            changes: Vec::new(),
            backups: Vec::new(),
            experimental: false,
            cli_source: None,
        }
    }

    fn change(&mut self, msg: impl Into<String>) {
        self.changes.push(msg.into());
    }

    fn note_path(&mut self, path: &Path) {
        self.paths.push(path.to_string_lossy().to_string());
    }

    fn write(&mut self, path: &Path, data: &[u8]) -> Result<(), String> {
        let unchanged = std::fs::read(path).map(|cur| cur == data).unwrap_or(false);
        if unchanged {
            return Ok(());
        }
        self.note_path(path);
        if self.dry_run {
            return Ok(());
        }
        if path.exists() {
            if let Some(backup) = backup_file(path)? {
                self.backups.push(backup.to_string_lossy().to_string());
            }
        }
        atomic_write(path, data)
    }

    fn write_str(&mut self, path: &Path, text: &str) -> Result<(), String> {
        self.write(path, text.as_bytes())
    }

    fn write_json(&mut self, path: &Path, value: &Value) -> Result<(), String> {
        let mut rendered = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
        rendered.push('\n');
        self.write(path, rendered.as_bytes())
    }

    fn remove_dir(&mut self, dir: &Path) -> Result<(), String> {
        if !dir.exists() {
            return Ok(());
        }
        self.note_path(dir);
        if self.dry_run {
            return Ok(());
        }
        std::fs::remove_dir_all(dir).map_err(|e| format!("删除 {} 失败：{e}", dir.display()))
    }

    fn install_cli(&mut self, plugin_root: &Path) -> Result<(), String> {
        let exe_name = paths::cli_exe_name();
        let dest = plugin_root.join(exe_name);
        let src = cli_source()?;
        self.cli_source = Some(src.to_string_lossy().to_string());
        let same_size = match (std::fs::metadata(&dest), std::fs::metadata(&src)) {
            (Ok(a), Ok(b)) => a.len() == b.len(),
            _ => false,
        };
        if same_size {
            return Ok(());
        }
        self.note_path(&dest);
        if self.dry_run {
            return Ok(());
        }
        std::fs::create_dir_all(plugin_root)
            .map_err(|e| format!("创建 {} 失败：{e}", plugin_root.display()))?;
        let tmp = plugin_root.join(format!("{exe_name}.agentbell-tmp"));
        std::fs::copy(&src, &tmp).map_err(|e| format!("复制 {exe_name} 失败：{e}"))?;
        std::fs::rename(&tmp, &dest).map_err(|e| format!("替换 {exe_name} 失败：{e}"))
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
        if self.experimental {
            out["experimental"] = json!(true);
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
    paths::home_dir().ok_or_else(|| "无法确定用户目录（USERPROFILE/HOME）".to_string())
}

fn ensure_exists(path: &Path, hint: &str) -> Result<(), String> {
    if path.exists() {
        Ok(())
    } else {
        Err(format!("未检测到 {hint}（{}）", path.display()))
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

fn timestamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

fn backup_file(path: &Path) -> Result<Option<PathBuf>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let backup = path.with_file_name(format!("{name}.agentbell-backup-{}", timestamp()));
    std::fs::copy(path, &backup).map_err(|e| format!("备份 {} 失败：{e}", path.display()))?;
    Ok(Some(backup))
}

fn atomic_write(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("创建 {} 失败：{e}", parent.display()))?;
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("非法路径：{}", path.display()))?;
    let tmp = path.with_file_name(format!("{name}.agentbell-tmp"));
    std::fs::write(&tmp, data).map_err(|e| format!("写入 {} 失败：{e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("替换 {} 失败：{e}", path.display()))
}

fn read_json(path: &Path) -> Result<Value, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
    serde_json::from_str(&raw)
        .map_err(|e| format!("{} 不是合法 JSON：{e}", path.display()))
}

fn plugins_object<'a>(cfg: &'a mut Value, path: &Path) -> Result<&'a mut Map<String, Value>, String> {
    cfg.get_mut("plugins")
        .and_then(|p| p.as_object_mut())
        .ok_or_else(|| format!("{} 缺少 plugins 对象", path.display()))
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
    let root = cfg
        .as_object_mut()
        .ok_or_else(|| format!("{} 顶层不是对象", settings.display()))?;
    let enabled = root
        .entry("enabledPlugins")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| format!("{} 的 enabledPlugins 不是对象", settings.display()))?;
    if enabled.get(key).and_then(|v| v.as_bool()) == Some(true) {
        return Ok(());
    }
    enabled.insert(key.to_string(), json!(true));
    j.write_json(settings, &cfg)?;
    j.change(format!(
        "{}: enabledPlugins[{key}] = true",
        settings.file_name().and_then(|n| n.to_str()).unwrap_or("settings.json")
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
    j.change(format!("移除 enabledPlugins[{key}]"));
    Ok(())
}

/* ---------------- Claude Code ---------------- */

fn cc_home() -> Result<PathBuf, String> {
    let dir = home_dir()?.join(".claude");
    ensure_exists(&dir, "Claude Code（~/.claude）")?;
    Ok(dir)
}

/// Claude Code 的 hook command 是 shell 字符串（非 argv），
/// 用双引号包住正斜杠路径，避免反斜杠转义与空格问题。
fn cc_hook_command(event: &str) -> String {
    let exe = paths::cli_source()
        .map(|p| forward_slash(&p))
        .map_err(|e| e.to_string())
        .unwrap_or_else(|_| "agentbell-cli".into());
    format!("\"{exe}\" hook --agent claudecode --event {event} --managed-by agentbell")
}

fn cc_hooks() -> Value {
    // Claude Code 没有 PermissionRequest / PostToolUseFailure：
    // 审批等待用 Notification 事件承接。
    json!({
        "hooks": {
            "UserPromptSubmit": [{ "hooks": [{ "type": "command", "command": cc_hook_command("prompt"), "timeout": 2 }] }],
            "Stop": [{ "hooks": [{ "type": "command", "command": cc_hook_command("stop"), "timeout": 2 }] }],
            "Notification": [{ "hooks": [{ "type": "command", "command": cc_hook_command("permission"), "timeout": 2 }] }],
        }
    })
}

fn is_cc_managed(entry: &Value) -> bool {
    entry
        .get("hooks")
        .and_then(|h| h.as_array())
        .map(|hooks| {
            hooks.iter().any(|hook| {
                hook.get("command")
                    .and_then(|c| c.as_str())
                    .map(|c| c.contains("agentbell"))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

pub fn install_claudecode(dry_run: bool) -> Result<Value, String> {
    let home = cc_home()?;
    let settings = home.join("settings.json");
    let skill_target = home.join("skills").join("agentbell-notify").join("SKILL.md");

    let mut j = Journal::new("claudecode", dry_run);

    let mut cfg: Value = if settings.exists() {
        read_json(&settings)?
    } else {
        json!({})
    };
    let root = cfg
        .as_object_mut()
        .ok_or_else(|| format!("{} 顶层不是对象", settings.display()))?;
    let hooks = root
        .entry("hooks".to_string())
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| "hooks 不是对象".to_string())?;
    for (event, entries) in cc_hooks()
        .get("hooks")
        .and_then(|h| h.as_object())
        .ok_or_else(|| "生成的 hooks 无效".to_string())?
    {
        let arr = hooks
            .entry(event.clone())
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| format!("hooks.{event} 不是数组"))?;
        let before = arr.len();
        arr.retain(|entry| !is_cc_managed(entry));
        arr.push(entries[0].clone());
        if arr.len() != before {
            j.change(format!("hooks.{event} 已更新 AgentBell 条目"));
        }
    }
    j.write_json(&settings, &cfg)?;
    j.change(format!("写入 {}", settings.display()));

    j.write_str(&skill_target, crate::SKILL_MD)?;
    j.change("技能包 agentbell-notify 已写入 ~/.claude/skills");
    j.change("请新建一个 Claude Code 会话使 hooks 生效");
    Ok(j.finish())
}

pub fn uninstall_claudecode(dry_run: bool) -> Result<Value, String> {
    let home = cc_home()?;
    let settings = home.join("settings.json");
    let skill_dir = home.join("skills").join("agentbell-notify");

    let mut j = Journal::new("claudecode", dry_run);

    if settings.exists() {
        let mut cfg = read_json(&settings)?;
        let mut removed = 0usize;
        if let Some(events) = cfg
            .get_mut("hooks")
            .and_then(|h| h.as_object_mut())
        {
            for (_, value) in events.iter_mut() {
                if let Some(arr) = value.as_array_mut() {
                    let before = arr.len();
                    arr.retain(|entry| !is_cc_managed(entry));
                    removed += before - arr.len();
                }
            }
        }
        if removed > 0 {
            j.write_json(&settings, &cfg)?;
            j.change(format!("移除 {removed} 个托管 hook 条目"));
        } else {
            j.change("未发现 AgentBell 托管条目");
        }
    }

    j.remove_dir(&skill_dir)?;
    j.change("删除 AgentBell 生成的技能目录");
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
            "PermissionRequest": [{ "async": true, "hooks": [qoder_hook("permission", "agentbell-permission")] }],
        }
    })
}

pub fn install_qoder(dry_run: bool) -> Result<Value, String> {
    let plugin_dir = home_dir()?.join(".qoder-cn").join("plugins");
    let registry = plugin_dir.join("installed_plugins_v2.json");
    ensure_exists(&registry, "Qoder CN（~/.qoder-cn/plugins/installed_plugins_v2.json）")?;
    let settings = home_dir()?.join(".qoder-cn").join("settings.json");
    // 沿用 Qoder 本地插件先例（data@local）的安装位置：plugins/cache/local/<name>/<version>
    let root = plugin_dir
        .join("cache")
        .join("local")
        .join(QODER_NAME)
        .join(VERSION);

    let mut j = Journal::new("qodercn", dry_run);

    let manifest = serde_json::to_string_pretty(&qoder_manifest()).map_err(|e| e.to_string())? + "\n";
    let hooks = serde_json::to_string_pretty(&qoder_hooks()).map_err(|e| e.to_string())? + "\n";
    j.write_str(&root.join(".qoder-plugin").join("plugin.json"), &manifest)?;
    j.change("生成插件包：.qoder-plugin/plugin.json");
    j.write_str(&root.join("hooks").join("hooks.json"), &hooks)?;
    j.change("生成插件 hooks：hooks/hooks.json（UserPromptSubmit / Stop / PermissionRequest）");
    j.install_cli(&root)?;
    j.change(format!(
        "复制 {} → {}",
        paths::cli_exe_name(),
        root.join(paths::cli_exe_name()).display()
    ));

    let mut registry_value = read_json(&registry)?;
    let plugins = plugins_object(&mut registry_value, &registry)?;
    let removed = prune_plugins(plugins, QODER_KEY, "local:plugin:agentbell");
    if removed > 0 {
        j.change(format!("installed_plugins_v2.json: 替换 {removed} 个旧托管条目"));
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
    j.write_json(&registry, &registry_value)?;
    j.change(format!("installed_plugins_v2.json: 登记 {QODER_KEY}（scope=user）"));
    enable_plugin_in_settings(&settings, QODER_KEY, &mut j)?;

    Ok(j.finish())
}

pub fn uninstall_qoder(dry_run: bool) -> Result<Value, String> {
    let plugin_dir = home_dir()?.join(".qoder-cn").join("plugins");
    let registry = plugin_dir.join("installed_plugins_v2.json");
    ensure_exists(&registry, "Qoder CN（~/.qoder-cn/plugins/installed_plugins_v2.json）")?;
    let settings = home_dir()?.join(".qoder-cn").join("settings.json");
    // 沿用 Qoder 本地插件先例（data@local）的安装位置：plugins/cache/local/<name>/<version>
    let root = plugin_dir
        .join("cache")
        .join("local")
        .join(QODER_NAME)
        .join(VERSION);

    let mut j = Journal::new("qodercn", dry_run);
    let mut registry_value = read_json(&registry)?;
    let plugins = plugins_object(&mut registry_value, &registry)?;
    let removed = prune_plugins(plugins, QODER_KEY, "local:plugin:agentbell");
    if removed > 0 {
        j.write_json(&registry, &registry_value)?;
        j.change(format!("installed_plugins_v2.json: 移除 {removed} 个托管条目"));
    }
    disable_plugin_in_settings(&settings, QODER_KEY, &mut j)?;
    j.remove_dir(&root)?;
    j.change("删除 AgentBell 生成的 Qoder 插件目录");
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
        "timeout": 5,
    })
}

fn wb_hooks() -> Value {
    json!({
        "hooks": {
            "UserPromptSubmit": [{ "hooks": [wb_hook("prompt")] }],
            "Stop": [{ "hooks": [wb_hook("stop")] }],
            "PermissionRequest": [{ "hooks": [wb_hook("permission")] }],
        }
    })
}

pub fn install_workbuddy(dry_run: bool) -> Result<Value, String> {
    let plugins_dir = home_dir()?.join(".workbuddy").join("plugins");
    let registry = plugins_dir.join("installed_plugins.json");
    ensure_exists(&registry, "WorkBuddy（~/.workbuddy/plugins/installed_plugins.json）")?;
    let known = plugins_dir.join("known_marketplaces.json");
    ensure_exists(&known, "WorkBuddy（~/.workbuddy/plugins/known_marketplaces.json）")?;
    let settings = home_dir()?.join(".workbuddy").join("settings.json");

    let market = wb_market_root()?;
    let plugin_root = market.join("plugins").join(WB_NAME);

    let mut j = Journal::new("workbuddy", dry_run);

    let marketplace = serde_json::to_string_pretty(&wb_marketplace()).map_err(|e| e.to_string())? + "\n";
    j.write_str(&market.join(".codebuddy-plugin").join("marketplace.json"), &marketplace)?;
    j.change("生成本地市场：marketplaces/agentbell-local/.codebuddy-plugin/marketplace.json");

    let manifest = serde_json::to_string_pretty(&wb_manifest()).map_err(|e| e.to_string())? + "\n";
    let hooks = serde_json::to_string_pretty(&wb_hooks()).map_err(|e| e.to_string())? + "\n";
    j.write_str(&plugin_root.join(".codebuddy-plugin").join("plugin.json"), &manifest)?;
    j.change("生成插件 manifest：.codebuddy-plugin/plugin.json（hooks: hooks/hooks.json）");
    j.write_str(&plugin_root.join("hooks").join("hooks.json"), &hooks)?;
    j.change("生成插件 hooks：hooks/hooks.json（shell 字符串 + ${CODEBUDDY_PLUGIN_ROOT}）");
    j.install_cli(&plugin_root)?;
    j.change(format!(
        "复制 {} → {}",
        paths::cli_exe_name(),
        plugin_root.join(paths::cli_exe_name()).display()
    ));

    let mut known_value = read_json(&known)?;
    let root = known_value
        .as_object_mut()
        .ok_or_else(|| "known_marketplaces.json 顶层不是对象".to_string())?;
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
    j.change(format!("known_marketplaces.json: 登记本地市场 {WB_MARKET}"));

    let mut registry_value = read_json(&registry)?;
    let plugins = plugins_object(&mut registry_value, &registry)?;
    let removed = prune_plugins(plugins, WB_KEY, "");
    if removed > 0 {
        j.change(format!("installed_plugins.json: 替换 {removed} 个旧托管条目"));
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
    j.change(format!("installed_plugins.json: 登记 {WB_KEY}（scope=user）"));
    enable_plugin_in_settings(&settings, WB_KEY, &mut j)?;

    Ok(j.finish())
}

pub fn uninstall_workbuddy(dry_run: bool) -> Result<Value, String> {
    let plugins_dir = home_dir()?.join(".workbuddy").join("plugins");
    let registry = plugins_dir.join("installed_plugins.json");
    ensure_exists(&registry, "WorkBuddy（~/.workbuddy/plugins/installed_plugins.json）")?;
    let known = plugins_dir.join("known_marketplaces.json");
    let settings = home_dir()?.join(".workbuddy").join("settings.json");
    let market = wb_market_root()?;

    let mut j = Journal::new("workbuddy", dry_run);
    let mut registry_value = read_json(&registry)?;
    let plugins = plugins_object(&mut registry_value, &registry)?;
    let removed = prune_plugins(plugins, WB_KEY, "");
    if removed > 0 {
        j.write_json(&registry, &registry_value)?;
        j.change(format!("installed_plugins.json: 移除 {removed} 个托管条目"));
    }

    if known.exists() {
        let mut known_value = read_json(&known)?;
        if let Some(root) = known_value.as_object_mut() {
            if root.remove(WB_MARKET).is_some() {
                j.write_json(&known, &known_value)?;
                j.change(format!("known_marketplaces.json: 移除 {WB_MARKET}"));
            }
        }
    }

    disable_plugin_in_settings(&settings, WB_KEY, &mut j)?;
    j.remove_dir(&market)?;
    j.change("删除 AgentBell 生成的 WorkBuddy 本地市场目录");
    Ok(j.finish())
}

/* ---------------- Codex ---------------- */

fn codex_market_root() -> PathBuf {
    paths::data_dir().join("marketplaces").join("codex")
}

fn codex_marketplace() -> Value {
    json!({
        "name": CODEX_MARKET,
        "interface": { "displayName": "AgentBell Local" },
        "plugins": [{
            "name": CODEX_NAME,
            "source": { "source": "local", "path": "./plugins/agentbell" },
            "policy": { "installation": "AVAILABLE", "authentication": "NONE" },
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
    let raw = path.to_string_lossy();
    format!("\"{}\"", raw.replace('\\', "\\\\").replace('"', "\\\""))
}

fn codex_block(market: &Path) -> String {
    format!(
        "{BEGIN}\n[marketplaces.{CODEX_MARKET}]\nsource_type = \"local\"\nsource = {source}\n\n[plugins.\"{CODEX_KEY}\"]\nenabled = true\n{END}\n",
        source = toml_string(market),
    )
}

/// 去掉托管段落；返回(新文本, 是否移除)。
fn strip_codex_block(text: &str) -> (String, bool) {
    let Some(start) = text.find(BEGIN) else {
        return (text.to_string(), false);
    };
    let Some(end_rel) = text[start..].find(END) else {
        return (text.to_string(), false);
    };
    let end = start + end_rel + END.len();
    let mut out = text[..start]
        .trim_end_matches(|c| c == '\r' || c == '\n')
        .to_string();
    let rest = text[end..].trim_start_matches(|c| c == '\r' || c == '\n');
    out.push('\n');
    if !rest.is_empty() {
        out.push('\n');
        out.push_str(rest);
    }
    (out, true)
}

fn codex_config_path() -> Result<PathBuf, String> {
    let path = home_dir()?.join(".codex").join("config.toml");
    ensure_exists(&path, "Codex（~/.codex/config.toml）")?;
    Ok(path)
}

pub fn install_codex(dry_run: bool) -> Result<Value, String> {
    let config = codex_config_path()?;
    let market = codex_market_root();
    let plugin_root = market.join("plugins").join(CODEX_NAME);

    let mut j = Journal::new("codex", dry_run);

    let marketplace = serde_json::to_string_pretty(&codex_marketplace()).map_err(|e| e.to_string())? + "\n";
    j.write_str(&market.join(".agents").join("plugins").join("marketplace.json"), &marketplace)?;
    j.change("生成 Codex 本地市场：.agents/plugins/marketplace.json");

    let manifest = serde_json::to_string_pretty(&codex_manifest()).map_err(|e| e.to_string())? + "\n";
    let hooks = serde_json::to_string_pretty(&codex_hooks()).map_err(|e| e.to_string())? + "\n";
    j.write_str(&plugin_root.join(".codex-plugin").join("plugin.json"), &manifest)?;
    j.change("生成插件 manifest：.codex-plugin/plugin.json（hooks: ./hooks/hooks.json）");
    j.write_str(&plugin_root.join("hooks").join("hooks.json"), &hooks)?;
    j.change("生成插件 hooks：hooks/hooks.json（${CLAUDE_PLUGIN_ROOT}）");
    j.install_cli(&plugin_root)?;
    j.change(format!(
        "复制 {} → {}",
        paths::cli_exe_name(),
        plugin_root.join(paths::cli_exe_name()).display()
    ));

    let raw = std::fs::read_to_string(&config).map_err(|e| e.to_string())?;
    let (stripped, replaced) = strip_codex_block(&raw);
    let mut next = stripped
        .trim_end_matches(|c| c == '\r' || c == '\n')
        .to_string();
    next.push_str("\n\n");
    next.push_str(&codex_block(&market));
    j.write_str(&config, &next)?;
    j.change(if replaced {
        "config.toml: 受管段落已存在，先移除再追加".to_string()
    } else {
        "config.toml: 追加 [marketplaces.agentbell-local] 与 [plugins.\"agentbell@agentbell-local\"]".to_string()
    });
    j.change("config.toml: 未改动 notify 及其它既有配置");
    Ok(j.finish())
}

pub fn uninstall_codex(dry_run: bool) -> Result<Value, String> {
    let config = codex_config_path()?;
    let market = codex_market_root();

    let mut j = Journal::new("codex", dry_run);
    let raw = std::fs::read_to_string(&config).map_err(|e| e.to_string())?;
    let (stripped, removed) = strip_codex_block(&raw);
    if removed {
        j.write_str(&config, &stripped)?;
        j.change("config.toml: 移除 agentbell 受管段落（notify 保持不变）");
    } else {
        j.change("config.toml: 未发现 agentbell 受管段落");
    }
    j.remove_dir(&market)?;
    j.change("删除 AgentBell 生成的 Codex 本地市场目录");
    Ok(j.finish())
}

/* ---------------- DSH（实验性） ---------------- */

fn dsh_profile(profile: Option<&str>) -> Result<(String, PathBuf, PathBuf), String> {
    let dir = home_dir()?.join(".dsh").join("profiles");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map_err(|e| format!("读取 {} 失败：{e}", dir.display()))?
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().join("package.json").exists())
        .filter_map(|entry| entry.file_name().to_str().map(|s| s.to_string()))
        .collect();
    names.sort();
    let chosen = match profile {
        Some(p) if names.iter().any(|n| n.as_str() == p) => p.to_string(),
        Some(p) => return Err(format!("未找到 DSH profile：{p}")),
        None if names.iter().any(|n| n == "tauri") => "tauri".to_string(),
        None => names
            .first()
            .cloned()
            .ok_or_else(|| "~/.dsh/profiles 下没有可用 profile".to_string())?,
    };
    let base = dir.join(&chosen);
    Ok((chosen, base.join("package.json"), base.join("cordis.patch.yml")))
}

fn dsh_package() -> Value {
    json!({
        "name": DSH_PKG,
        "version": VERSION,
        "private": true,
        "type": "module",
        "main": "lib/index.js",
        "exports": { ".": "./lib/index.js" },
        "peerDependencies": {
            "@deepseek-ai/cordis": "^4.0.2",
            "@deepseek-ai/dsh-agent": "^0.1.5-rc.1",
        },
    })
}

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

export const name = '{pkg}'
export const inject = ['agent']

export function apply(ctx) {{
  let lastStatus = 'idle'
  let lastTurn = -1
  ctx.on('agent/status', ({{ status }}) => {{
    lastStatus = status
  }})
  ctx.on('agent/turn-stopping', ({{ agent, turn }}) => {{
    if (typeof turn === 'number') {{
      if (turn === lastTurn) return
      lastTurn = turn
    }}
    notify('stop', {{ session_id: agent?.id, cwd: agent?.cwd, status: lastStatus }})
  }})
  ctx.on('approval/request', (req, next) => {{
    notify('permission', {{
      session_id: req?.agent?.id,
      cwd: req?.agent?.cwd,
      tool_name: req?.toolName,
      message: req?.displayReason || req?.reason,
    }})
    return next()
  }})
}}
"#,
        cli = cli,
        pkg = DSH_PKG,
    )
}

fn dsh_patch_fragment(cli: &Path) -> String {
    format!(
        "# AgentBell DSH loader patch 片段（experimental，注册格式未确证）\n- insert:\n    - id: agentbell\n      name: {pkg}\n      config:\n        cli: {cli}\n",
        pkg = DSH_PKG,
        cli = serde_json::to_string(&forward_slash(cli)).unwrap_or_default(),
    )
}

pub fn install_dsh(dry_run: bool, profile: Option<&str>) -> Result<Value, String> {
    let (profile_name, patch_yml) = {
        let (profile_name, _package_json, patch_yml) = dsh_profile(profile)?;
        (profile_name, patch_yml)
    };
    let root = paths::data_dir().join("plugins").join("dsh");
    let cli = cli_source()?;

    let mut j = Journal::new("dsh", dry_run);
    j.experimental = true;

    let package = serde_json::to_string_pretty(&dsh_package()).map_err(|e| e.to_string())? + "\n";
    j.write_str(&root.join("package.json"), &package)?;
    j.change("生成 Cordis 插件包：package.json");
    j.write_str(&root.join("lib").join("index.js"), &dsh_index_js(&cli))?;
    j.change("生成插件入口：lib/index.js（监听 agent/turn-stopping、agent/status、approval/request）");
    j.write_str(&root.join("agentbell-patch.fragment.yml"), &dsh_patch_fragment(&cli))?;
    j.change("生成 cordis.patch.yml 片段预览（experimental）");

    j.change(format!(
        "{}: package.json 需追加 dependencies[{DSH_PKG}] = file:{}（experimental，未写入）",
        profile_name,
        forward_slash(&root)
    ));
    j.change(format!(
        "{}: dsh.profile.bundles 需追加 {DSH_PKG}（experimental，未写入）",
        profile_name
    ));
    j.change(format!(
        "{}: cordis.patch.yml 需插入 agentbell loader 条目（experimental，未写入）",
        patch_yml.display()
    ));
    j.change("DSH 注册格式未在本机确证，真实 install 只生成插件包，不修改 ~/.dsh 配置");
    Ok(j.finish())
}

pub fn uninstall_dsh(dry_run: bool, profile: Option<&str>) -> Result<Value, String> {
    let (profile_name, _package_json, patch_yml) = dsh_profile(profile)?;
    let root = paths::data_dir().join("plugins").join("dsh");

    let mut j = Journal::new("dsh", dry_run);
    j.experimental = true;
    j.remove_dir(&root)?;
    j.change("删除 AgentBell 生成的 DSH 插件包");
    j.change(format!(
        "{}: 需人工从 dependencies 与 dsh.profile.bundles 移除 {DSH_PKG}（experimental，未写入）",
        profile_name
    ));
    j.change(format!(
        "{}: 需人工移除 agentbell loader 条目（experimental，未写入）",
        patch_yml.display()
    ));
    Ok(j.finish())
}
