//! 「这次该用哪种界面语言」的判断：与桌面程序的「界面语言」是同一份设置。
//! 命令行与对话接入服务（agentbell-mcp）共用这个模块。
//!
//! 读数据目录 settings.json 里的 ui_language（存盘写法与桌面程序的 UiLanguage 一致：
//! auto / zh_cn / zh_tw / en / ja / es）。选「跟随系统」、文件不存在或内容读不出来时，
//! 按系统显示语言——与桌面程序读不出设置时退回默认档（跟随系统）的结果一致，
//! 所以命令行与托盘程序说同一种语言，且桌面程序没在运行时命令行照样能判断。
//! 一次进程只需要判一次，结果进程内复用。

use crate::i18n::Lang;
// 两个平台各用只在自己那边用到的转换函数，按平台引入，避免另一边报「引入未使用」。
#[cfg(not(windows))]
use crate::i18n::lang_from_env_value;
#[cfg(windows)]
use crate::i18n::lang_from_langid;
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

const MAX_SETTINGS_READ_BYTES: u64 = 1024 * 1024;
type LangCacheKey = Option<(SystemTime, u64)>;

static RESOLVED: OnceLock<Lang> = OnceLock::new();
static CACHED_BY_MTIME: OnceLock<Mutex<(LangCacheKey, Lang)>> = OnceLock::new();

fn file_cache_key(path: &std::path::Path) -> LangCacheKey {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

fn resolve_from_path(path: &std::path::Path, system: Lang) -> Lang {
    match crate::history_stats::read_bounded_lossy(path, MAX_SETTINGS_READ_BYTES) {
        Some(raw) => resolve_from_settings_json(&raw, system),
        None => system,
    }
}

fn current_lang_from_path(
    path: &std::path::Path,
    cache: &Mutex<(LangCacheKey, Lang)>,
    system: Lang,
) -> Lang {
    let key = file_cache_key(path);
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if guard.0 == key {
        return guard.1;
    }
    let fresh = resolve_from_path(path, system);
    *guard = (key, fresh);
    fresh
}

/// 本次运行使用的语言（进程内第一次用到时判定，之后复用；适合命令行等短进程）。
pub fn lang() -> Lang {
    *RESOLVED.get_or_init(resolve)
}

/// 动态语言判定：按 settings.json 修改时间与大小缓存，适合长驻的 MCP 服务即时跟随界面语言切换。
pub fn current_lang() -> Lang {
    let settings_path = crate::paths::data_dir().join("settings.json");
    let system = system_lang();
    let cache = CACHED_BY_MTIME.get_or_init(|| {
        let key = file_cache_key(&settings_path);
        Mutex::new((key, resolve_from_path(&settings_path, system)))
    });
    current_lang_from_path(&settings_path, cache, system)
}

fn resolve() -> Lang {
    let settings_path = crate::paths::data_dir().join("settings.json");
    resolve_from_path(&settings_path, system_lang())
}

/// 纯函数：settings.json 全文 + 系统语言 → 本次该用的语言。
/// 认不出的取值按「跟随系统」处理：桌面程序遇到整份设置读不出来的情况也是退回
/// 默认档，两边结果一致。
pub fn resolve_from_settings_json(raw: &str, system: Lang) -> Lang {
    let value: serde_json::Value = serde_json::from_str(raw).unwrap_or(serde_json::Value::Null);
    match value.get("ui_language").and_then(|v| v.as_str()) {
        Some("zh_cn") => Lang::ZhCn,
        Some("zh_tw") => Lang::ZhTw,
        Some("en") => Lang::En,
        Some("ja") => Lang::Ja,
        Some("es") => Lang::Es,
        _ => system,
    }
}

/// 系统显示语言：Windows 读当前用户的界面语言 ID（与桌面程序用的同一个系统接口，
/// 这里直接声明接口、不额外引依赖）；其余平台按 LC_ALL → LC_MESSAGES → LANG 读环境变量。
pub fn system_lang() -> Lang {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetUserDefaultUILanguage() -> u16;
        }
        // SAFETY：GetUserDefaultUILanguage 无参数、不分配内存；失败时返回 0。
        let raw = unsafe { GetUserDefaultUILanguage() };
        if raw == 0 {
            Lang::En
        } else {
            lang_from_langid(raw)
        }
    }
    #[cfg(not(windows))]
    {
        for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(value) = std::env::var(key) {
                if !value.trim().is_empty() {
                    return lang_from_env_value(&value);
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            if let Ok(output) = std::process::Command::new("defaults")
                .args(["read", "-g", "AppleLanguages"])
                .output()
            {
                if output.status.success() {
                    let text = String::from_utf8_lossy(&output.stdout);
                    if let Some(first) = text
                        .lines()
                        .map(str::trim)
                        .find(|l| !l.is_empty() && *l != "(" && *l != ")")
                    {
                        let cleaned = first.trim_matches(|c| c == '"' || c == ',' || c == ' ');
                        if !cleaned.is_empty() {
                            return lang_from_env_value(cleaned);
                        }
                    }
                }
            }
        }
        Lang::En
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 设置里固定了语言：按设置走，不看系统语言。
    #[test]
    fn fixed_language_in_settings_wins() {
        for (code, lang) in [
            ("zh_cn", Lang::ZhCn),
            ("zh_tw", Lang::ZhTw),
            ("en", Lang::En),
            ("ja", Lang::Ja),
            ("es", Lang::Es),
        ] {
            let raw = format!(r#"{{"autostart": true, "ui_language": "{code}"}}"#);
            assert_eq!(
                resolve_from_settings_json(&raw, Lang::ZhCn),
                lang,
                "设置写了 {code}"
            );
        }
    }

    /// 「跟随系统」、没有这个字段、文件损坏、认不出的取值：都按系统语言。
    #[test]
    fn auto_missing_broken_or_unknown_falls_back_to_system() {
        for raw in [
            r#"{"ui_language": "auto"}"#,
            "{}",
            "not json at all",
            r#"{"ui_language": "klingon"}"#,
            r#"{"ui_language": 42}"#,
        ] {
            assert_eq!(
                resolve_from_settings_json(raw, Lang::Ja),
                Lang::Ja,
                "输入：{raw}"
            );
            assert_eq!(
                resolve_from_settings_json(raw, Lang::En),
                Lang::En,
                "输入：{raw}"
            );
        }
    }

    /// 探测函数在测试机上必须能跑通并返回合法档位（各台机器的系统语言不同，
    /// 不做具体值断言）。
    #[test]
    fn system_lang_returns_a_supported_language() {
        assert!(Lang::all().contains(&system_lang()), "{:?}", system_lang());
    }

    #[test]
    fn current_lang_cache_reloads_on_change_and_tolerates_bad_utf8() {
        let dir = std::env::temp_dir().join(format!("agentbell-langpref-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let cache = Mutex::new((None, Lang::Es));

        assert_eq!(current_lang_from_path(&path, &cache, Lang::Es), Lang::Es);

        std::fs::write(&path, r#"{"ui_language":"zh_tw"}"#).unwrap();
        assert_eq!(current_lang_from_path(&path, &cache, Lang::Es), Lang::ZhTw);

        std::fs::write(&path, r#"{"ui_language":"ja"}"#).unwrap();
        assert_eq!(current_lang_from_path(&path, &cache, Lang::Es), Lang::Ja);

        std::fs::write(&path, b"\xff\xfe{\"ui_language\":\"en\"}").unwrap();
        assert_eq!(current_lang_from_path(&path, &cache, Lang::Es), Lang::Es);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
