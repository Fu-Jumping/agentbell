//! 系统显示语言探测（第 2 波多语言骨架）：把「跟随系统语言」档落到具体语言。
//!
//! - Windows：读系统显示语言（GetUserDefaultUILanguage），繁体中文地区
//!   （台湾/香港/澳门/繁体通用）映射繁中，其余中文映射简中，日语映射日文，西语
//! - 非 Windows：读 LC_ALL / LC_MESSAGES / LANG 环境变量，同一套映射纯函数
//!   （在 core::i18n）负责判定。
//!
//! 探测结果进程内缓存（OnceLock）：「跟随系统」档在每次取生效语言时直接拿
//! 缓存值，不重复调系统接口；Settings::default() 绝不做探测（保持零耗时，
//! 见 settings.rs 里 Default 的既有约定）。

use agentbell_core::i18n::Lang;
use std::sync::OnceLock;

/// 本进程的系统显示语言缓存（首次使用时探测一次）。
static SYSTEM_LANG: OnceLock<Lang> = OnceLock::new();

/// 当前系统显示语言（带缓存）。探测失败回英文兜底（非中文环境按英文最不违和，
/// 与「认不出的语言回英文」同一口径）。
pub fn system_lang() -> Lang {
    *SYSTEM_LANG.get_or_init(detect_system_lang)
}

/// 实际探测（不带缓存，供测试重算）：Windows 走系统接口，其他平台读环境变量。
pub fn detect_system_lang() -> Lang {
    #[cfg(windows)]
    {
        lang_from_windows_ui_language().unwrap_or(Lang::En)
    }
    #[cfg(not(windows))]
    {
        detect_lang_from_env()
    }
}

/// Windows：读系统显示语言（LANGID）映射到支持的语言。
#[cfg(windows)]
fn lang_from_windows_ui_language() -> Option<Lang> {
    use windows::Win32::Globalization::GetUserDefaultUILanguage;
    // SAFETY：GetUserDefaultUILanguage 无参数、不分配内存，返回当前用户的
    // 系统显示语言 ID；失败时返回 0，映射纯函数会把非中文 ID 归到英文。
    let raw = unsafe { GetUserDefaultUILanguage() };
    Some(agentbell_core::i18n::lang_from_langid(raw))
}

/// 非 Windows：按 LC_ALL → LC_MESSAGES → LANG 顺序读环境变量。
#[cfg(not(windows))]
fn detect_lang_from_env() -> Lang {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(key) {
            if !value.trim().is_empty() {
                return agentbell_core::i18n::lang_from_env_value(&value);
            }
        }
    }
    Lang::En
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 探测函数在测试机上必须能跑通并返回合法档位（不做具体值断言：
    /// 各台机器的系统语言不同）。
    #[test]
    fn detect_returns_a_valid_lang() {
        let lang = detect_system_lang();
        assert!(
            Lang::all().contains(&lang),
            "探测结果应是三档之一：{lang:?}"
        );
        // 带缓存的入口与直接探测一致（同一进程同一系统）。
        assert_eq!(system_lang(), lang);
    }
}
