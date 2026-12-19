use crate::i18n_cli::{tr, trf, CliKey};
use agentbell_core::paths;
use serde_json::{json, Value};
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub fn config_path() -> Result<PathBuf, String> {
    config_path_from(std::env::var_os("CODEX_HOME").as_deref(), paths::home_dir())
}

fn config_path_from(codex_home: Option<&OsStr>, home: Option<PathBuf>) -> Result<PathBuf, String> {
    let directory = codex_home
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.map(|path| path.join(".codex")))
        .ok_or_else(|| tr(CliKey::ErrNoCodexConfigDir).to_string())?;
    Ok(directory.join("config.toml"))
}

pub fn check(config: &Path) -> Value {
    let mut checks = Vec::new();
    let result = inspect(config, &mut checks);
    let detail = match &result {
        Ok(()) => tr(CliKey::HealthCodexLocalValid).to_string(),
        Err(error) => {
            if !checks
                .iter()
                .any(|c| c.get("ok").and_then(Value::as_bool) == Some(false))
            {
                checks.push(
                    json!({"item": tr(CliKey::ItemBlockingReason), "ok": false, "detail": error}),
                );
            }
            error.clone()
        }
    };
    json!({
        "item": trf(CliKey::ItemAgentIntegration, &["Codex"]),
        "status": if result.is_ok() { "pass" } else { "warn" },
        "detail": detail,
        "config": config.to_string_lossy(),
        "validation_scope": "local_files",
        "runtime_verified": false,
        "checks": checks,
        "fix": if result.is_ok() { String::new() } else { tr(CliKey::FixCodexCheck).to_string() },
    })
}

fn require(checks: &mut Vec<Value>, name: &str, valid: bool, detail: &str) -> Result<(), String> {
    checks.push(json!({"item": name, "ok": valid, "detail": detail}));
    if valid {
        Ok(())
    } else {
        Err(trf(CliKey::NameColonDetail, &[name, detail]))
    }
}

const MAX_CODEX_FILE_BYTES: u64 = 4 * 1024 * 1024;

fn read_bounded_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path).map_err(|error| {
        trf(
            CliKey::ErrCannotRead,
            &[&path.display().to_string(), &error.to_string()],
        )
    })?;
    let mut buf = Vec::new();
    file.take(MAX_CODEX_FILE_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|error| {
            trf(
                CliKey::ErrCannotRead,
                &[&path.display().to_string(), &error.to_string()],
            )
        })?;
    if buf.len() as u64 > MAX_CODEX_FILE_BYTES {
        return Err(trf(
            CliKey::ErrCannotRead,
            &[
                &path.display().to_string(),
                &format!("file exceeds {MAX_CODEX_FILE_BYTES} bytes"),
            ],
        ));
    }
    Ok(buf)
}

fn read_json(path: &Path) -> Result<Value, String> {
    let raw = read_bounded_bytes(path)?;
    serde_json::from_slice(&raw)
        .map_err(|_| trf(CliKey::ErrJsonUnparseable, &[&path.display().to_string()]))
}

fn inspect(config: &Path, checks: &mut Vec<Value>) -> Result<(), String> {
    let raw = String::from_utf8(read_bounded_bytes(config)?).map_err(|error| {
        trf(
            CliKey::ErrCannotRead,
            &[&config.display().to_string(), &error.to_string()],
        )
    })?;
    let settings: toml::Value = raw
        .parse()
        .map_err(|_| trf(CliKey::ErrTomlUnparseable, &[&config.display().to_string()]))?;
    require(
        checks,
        tr(CliKey::WbItemPluginEnabled),
        settings
            .get("plugins")
            .and_then(|plugins| plugins.get("agentbell@agentbell-local"))
            .and_then(|plugin| plugin.get("enabled"))
            .and_then(toml::Value::as_bool)
            == Some(true),
        tr(CliKey::CodexDetailEnabledTrue),
    )?;
    for feature in ["hooks", "plugins"] {
        require(
            checks,
            &trf(CliKey::CodexItemFeature, &[feature]),
            settings
                .get("features")
                .and_then(|features| features.get(feature))
                .and_then(toml::Value::as_bool)
                != Some(false),
            &trf(CliKey::CodexDetailFeatureNotDisabled, &[feature]),
        )?;
    }
    // 接入安全网（1.3 第 12 条）：用户自己的 notify 通知程序是单槽位字段、
    // 结构上放不下第二个；AgentBell 不占用它，经插件 hooks 并存转发。
    if let Some(notify) = settings.get("notify") {
        let configured = match notify {
            toml::Value::Array(list) => !list.is_empty(),
            toml::Value::String(text) => !text.is_empty(),
            _ => false,
        };
        if configured {
            checks.push(json!({
                "item": tr(CliKey::CodexItemUserNotify),
                "ok": true,
                "detail": tr(CliKey::CodexDetailUserNotify),
            }));
        }
    }
    let market_config = settings
        .get("marketplaces")
        .and_then(|markets| markets.get("agentbell-local"))
        .ok_or_else(|| tr(CliKey::ErrNoMarketConfig).to_string())?;
    require(
        checks,
        tr(CliKey::CodexItemMarketSource),
        market_config
            .get("source_type")
            .and_then(toml::Value::as_str)
            == Some("local"),
        tr(CliKey::CodexDetailMarketLocal),
    )?;
    let market = market_config
        .get("source")
        .and_then(toml::Value::as_str)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| tr(CliKey::ErrMarketSourceMissing).to_string())?;
    require(
        checks,
        tr(CliKey::CodexItemMarketPath),
        market.is_absolute(),
        tr(CliKey::CodexDetailMarketAbsolute),
    )?;
    let marketplace = read_json(&market.join(".agents/plugins/marketplace.json"))?;
    require(
        checks,
        tr(CliKey::CodexItemMarketName),
        marketplace["name"] == "agentbell-local",
        tr(CliKey::CodexDetailMarketName),
    )?;
    let entries = marketplace["plugins"]
        .as_array()
        .ok_or_else(|| tr(CliKey::ErrMarketPluginsNotArray).to_string())?;
    let matching: Vec<&Value> = entries
        .iter()
        .filter(|plugin| plugin["name"] == "agentbell")
        .collect();
    require(
        checks,
        tr(CliKey::CodexItemPluginEntry),
        matching.len() == 1,
        tr(CliKey::CodexDetailOneEntry),
    )?;
    let entry = matching[0];
    let authentication = entry["policy"].get("authentication");
    require(
        checks,
        tr(CliKey::CodexItemMarketPolicy),
        entry["policy"]["installation"] == "AVAILABLE"
            && authentication
                .map(|value| matches!(value.as_str(), Some("ON_INSTALL" | "ON_USE")))
                .unwrap_or(true),
        tr(CliKey::CodexDetailPolicy),
    )?;
    require(
        checks,
        tr(CliKey::CodexItemPluginSource),
        entry["source"]["source"] == "local",
        tr(CliKey::CodexDetailSourceLocal),
    )?;
    let relative = entry["source"]["path"]
        .as_str()
        .filter(|value| !value.is_empty())
        .map(Path::new)
        .ok_or_else(|| tr(CliKey::ErrPluginPathMissing).to_string())?;
    require(
        checks,
        tr(CliKey::CodexItemPluginPath),
        relative
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir)),
        tr(CliKey::CodexDetailPathInside),
    )?;
    let plugin = market.join(relative);
    let manifest = read_json(&plugin.join(".codex-plugin/plugin.json"))?;
    require(
        checks,
        tr(CliKey::CodexItemManifest),
        manifest["name"] == "agentbell"
            && manifest["version"]
                .as_str()
                .map(|value| !value.is_empty())
                .unwrap_or(false)
            && manifest["hooks"] == "./hooks/hooks.json",
        tr(CliKey::CodexDetailManifest),
    )?;
    let hooks = read_json(&plugin.join("hooks/hooks.json"))?;
    for (event, argument) in [
        ("Stop", "stop"),
        ("PermissionRequest", "permission"),
        ("UserPromptSubmit", "prompt"),
    ] {
        let command = format!("\"${{CLAUDE_PLUGIN_ROOT}}/{}\" hook --agent codex --event {argument} --managed-by agentbell", paths::cli_exe_name());
        let valid = hooks["hooks"][event]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(|entry| entry["hooks"].as_array())
                    .flatten()
                    .any(|hook| {
                        hook["type"] == "command"
                            && hook["command"] == command
                            && hook["timeout"]
                                .as_u64()
                                .map(|seconds| seconds > 0)
                                .unwrap_or(false)
                    })
            })
            .unwrap_or(false);
        require(
            checks,
            &trf(CliKey::CodexItemHookEvent, &[event]),
            valid,
            &trf(CliKey::CodexDetailHookCommand, &[event, argument]),
        )?;
    }
    let cli = plugin.join(paths::cli_exe_name());
    require(
        checks,
        tr(CliKey::CodexItemHookCli),
        cli.is_file(),
        &cli.to_string_lossy(),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        root: PathBuf,
        config: PathBuf,
        market: PathBuf,
        plugin: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("agentbell-codex-test-{}", uuid::Uuid::new_v4()));
            let market = root.join("market");
            let plugin = market.join("plugins/agentbell");
            std::fs::create_dir_all(market.join(".agents/plugins")).unwrap();
            std::fs::create_dir_all(plugin.join(".codex-plugin")).unwrap();
            std::fs::create_dir_all(plugin.join("hooks")).unwrap();
            let config = root.join("config.toml");
            let fixture = Self {
                root,
                config,
                market,
                plugin,
            };
            fixture.write_config(true);
            fixture.write_market(
                json!({ "installation": "AVAILABLE", "authentication": "ON_INSTALL" }),
            );
            fixture.write_json(
                &fixture.plugin.join(".codex-plugin/plugin.json"),
                &json!({
                    "name": "agentbell", "version": "0.1.0", "hooks": "./hooks/hooks.json"
                }),
            );
            let mut events = serde_json::Map::new();
            for (event, argument) in [
                ("Stop", "stop"),
                ("PermissionRequest", "permission"),
                ("UserPromptSubmit", "prompt"),
            ] {
                events.insert(event.into(), json!([{ "hooks": [{
                    "type": "command",
                    "command": format!("\"${{CLAUDE_PLUGIN_ROOT}}/{}\" hook --agent codex --event {argument} --managed-by agentbell", paths::cli_exe_name()),
                    "timeout": 5
                }] }]));
            }
            fixture.write_json(
                &fixture.plugin.join("hooks/hooks.json"),
                &json!({ "hooks": events }),
            );
            std::fs::write(fixture.plugin.join(paths::cli_exe_name()), b"fixture-cli").unwrap();
            fixture
        }

        fn write_json(&self, path: &Path, value: &Value) {
            std::fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
        }

        fn write_config(&self, enabled: bool) {
            std::fs::write(&self.config, format!(
                "notify = [\"existing-notifier\"]\n# agentbell:managed:begin\n[marketplaces.agentbell-local]\nsource_type = \"local\"\nsource = {}\n[plugins.\"agentbell@agentbell-local\"]\nenabled = {enabled}\n# agentbell:managed:end\n",
                serde_json::to_string(&self.market.to_string_lossy()).unwrap()
            )).unwrap();
        }

        fn write_market(&self, policy: Value) {
            self.write_json(&self.market.join(".agents/plugins/marketplace.json"), &json!({
                "name": "agentbell-local", "plugins": [{
                    "name": "agentbell", "source": { "source": "local", "path": "./plugins/agentbell" }, "policy": policy
                }]
            }));
        }

        fn assert_warning(&self) {
            assert_eq!(check(&self.config)["status"], "warn");
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn valid_files_are_not_claimed_as_runtime_verification() {
        let fixture = Fixture::new();
        let result = check(&fixture.config);
        assert_eq!(result["status"], "pass");
        assert_eq!(result["runtime_verified"], false);
        assert_eq!(result["validation_scope"], "local_files");
    }

    #[test]
    fn rejects_legacy_authentication_policy() {
        let fixture = Fixture::new();
        fixture.write_market(json!({ "installation": "AVAILABLE", "authentication": "NONE" }));
        fixture.assert_warning();
    }

    #[test]
    fn accepts_supported_or_default_authentication_policy() {
        let fixture = Fixture::new();
        for policy in [
            json!({"installation": "AVAILABLE"}),
            json!({"installation": "AVAILABLE", "authentication": "ON_USE"}),
        ] {
            fixture.write_market(policy);
            assert_eq!(check(&fixture.config)["status"], "pass");
        }
    }

    #[test]
    fn rejects_disabled_plugin() {
        let fixture = Fixture::new();
        fixture.write_config(false);
        fixture.assert_warning();
    }

    #[test]
    fn rejects_missing_marketplace() {
        let fixture = Fixture::new();
        std::fs::remove_file(fixture.market.join(".agents/plugins/marketplace.json")).unwrap();
        fixture.assert_warning();
    }

    #[test]
    fn rejects_malformed_marketplace() {
        let fixture = Fixture::new();
        std::fs::write(
            fixture.market.join(".agents/plugins/marketplace.json"),
            b"{",
        )
        .unwrap();
        fixture.assert_warning();
    }

    #[test]
    fn rejects_missing_manifest() {
        let fixture = Fixture::new();
        std::fs::remove_file(fixture.plugin.join(".codex-plugin/plugin.json")).unwrap();
        fixture.assert_warning();
    }

    #[test]
    fn rejects_missing_hooks() {
        let fixture = Fixture::new();
        fixture.write_json(
            &fixture.plugin.join("hooks/hooks.json"),
            &json!({"hooks": {}}),
        );
        fixture.assert_warning();
    }

    #[test]
    fn rejects_missing_cli() {
        let fixture = Fixture::new();
        std::fs::remove_file(fixture.plugin.join(paths::cli_exe_name())).unwrap();
        fixture.assert_warning();
    }

    #[test]
    fn rejects_explicitly_disabled_features() {
        let fixture = Fixture::new();
        for feature in ["hooks", "plugins"] {
            fixture.write_config(true);
            let mut config = std::fs::read_to_string(&fixture.config).unwrap();
            config.push_str(&format!("\n[features]\n{feature} = false\n"));
            std::fs::write(&fixture.config, config).unwrap();
            fixture.assert_warning();
        }
    }

    #[test]
    fn rejects_non_command_hook_entries() {
        let fixture = Fixture::new();
        let path = fixture.plugin.join("hooks/hooks.json");
        let mut hooks = read_json(&path).unwrap();
        hooks["hooks"]["Stop"][0]["hooks"][0]["type"] = json!("prompt");
        fixture.write_json(&path, &hooks);
        fixture.assert_warning();
    }

    #[test]
    fn rejects_plugin_paths_outside_marketplace() {
        let fixture = Fixture::new();
        let path = fixture.market.join(".agents/plugins/marketplace.json");
        let mut market = read_json(&path).unwrap();
        market["plugins"][0]["source"]["path"] = json!("../outside");
        fixture.write_json(&path, &market);
        fixture.assert_warning();
    }

    #[test]
    fn rejects_duplicate_plugin_entries() {
        let fixture = Fixture::new();
        let path = fixture.market.join(".agents/plugins/marketplace.json");
        let mut market = read_json(&path).unwrap();
        let duplicate = market["plugins"][0].clone();
        market["plugins"].as_array_mut().unwrap().push(duplicate);
        fixture.write_json(&path, &market);
        fixture.assert_warning();
    }

    #[test]
    fn rejects_invalid_toml_even_with_managed_markers() {
        let fixture = Fixture::new();
        let mut config = std::fs::read_to_string(&fixture.config).unwrap();
        config.push_str("invalid = [\n");
        std::fs::write(&fixture.config, config).unwrap();
        fixture.assert_warning();
    }

    #[test]
    fn honors_codex_home_without_user_home() {
        let directory = std::env::temp_dir().join("custom-codex-home");
        assert_eq!(
            config_path_from(Some(directory.as_os_str()), None).unwrap(),
            directory.join("config.toml")
        );
    }

    #[test]
    fn defaults_to_user_home_when_codex_home_is_empty() {
        let home = std::env::temp_dir().join("codex-user-home");
        assert_eq!(
            config_path_from(Some(OsStr::new("")), Some(home.clone())).unwrap(),
            home.join(".codex/config.toml")
        );
        assert!(config_path_from(None, None).is_err());
    }

    #[test]
    fn rejects_oversized_config_toml() {
        let fixture = Fixture::new();
        let big = format!("# {}\n", "x".repeat(4 * 1024 * 1024 + 64));
        std::fs::write(&fixture.config, big).unwrap();
        fixture.assert_warning();
    }
}
