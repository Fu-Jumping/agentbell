use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionHint {
    pub session_id: String,
    pub title: String,
    pub cwd: String,
    pub updated_at: String,
}

fn legacy_safe_name(session: &str) -> String {
    let mut out = String::with_capacity(session.len());
    for ch in session.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "session".into()
    } else {
        out
    }
}

fn is_windows_reserved(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// 生成安全且不冲突的会话文件名：限制前缀长度、规避 Windows 保留设备名，并附加原文 SHA-256 短哈希。
fn safe_name(session: &str) -> String {
    let mut prefix: String = session
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    if prefix.is_empty() || is_windows_reserved(&prefix) {
        prefix = format!("s_{prefix}");
    }
    let mut hasher = Sha256::new();
    hasher.update(session.as_bytes());
    let digest = hasher.finalize();
    let short_hash: String = digest[..6].iter().map(|b| format!("{b:02x}")).collect();
    format!("{prefix}_{short_hash}")
}

pub fn hint_path(session: &str) -> PathBuf {
    crate::paths::sessions_dir().join(format!("{}.json", safe_name(session)))
}

pub fn save_hint_in(dir: &Path, session: &str, title: &str, cwd: &str) -> std::io::Result<()> {
    let hint = SessionHint {
        session_id: session.to_string(),
        title: title.to_string(),
        cwd: cwd.to_string(),
        updated_at: crate::util::now_iso(),
    };
    let data = serde_json::to_vec(&hint).map_err(std::io::Error::other)?;
    let path = dir.join(format!("{}.json", safe_name(session)));
    crate::util::atomic_write(&path, &data)
}

pub fn save_hint(session: &str, title: &str, cwd: &str) -> std::io::Result<()> {
    crate::paths::ensure_dirs()?;
    save_hint_in(&crate::paths::sessions_dir(), session, title, cwd)
}

pub const MAX_SESSION_HINT_BYTES: u64 = 256 * 1024;

/// 读取单个会话线索 `.json` 文件：拒绝非 `.json` 扩展名、符号链接与超过 256 KiB 的文件。
pub fn read_hint_file(path: &Path) -> Option<SessionHint> {
    if path.extension().and_then(|e| e.to_str()) != Some("json") {
        return None;
    }
    if !std::fs::symlink_metadata(path)
        .ok()
        .map(|m| m.file_type().is_file())
        .unwrap_or(false)
    {
        return None;
    }
    let raw = crate::util::read_bounded_string(path, MAX_SESSION_HINT_BYTES).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn load_hint_in(dir: &Path, session: &str) -> Option<SessionHint> {
    let path = dir.join(format!("{}.json", safe_name(session)));
    if let Some(hint) = read_hint_file(&path) {
        return Some(hint);
    }
    // 兼容旧版未带哈希的文件名（长度安全时尝试读取）。
    let legacy = legacy_safe_name(session);
    if legacy.len() <= 120 && !is_windows_reserved(&legacy) {
        let legacy_path = dir.join(format!("{legacy}.json"));
        return read_hint_file(&legacy_path);
    }
    None
}

pub fn load_hint(session: &str) -> Option<SessionHint> {
    load_hint_in(&crate::paths::sessions_dir(), session)
}

/// 清理超过 max_age 未更新的旧会话标题缓存文件，避免长期运行后 sessions/ 无限膨胀。
pub fn prune_stale_hints_in(dir: &Path, max_age: Duration) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let cutoff = SystemTime::now().checked_sub(max_age);
    let Some(cutoff) = cutoff else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if !entry.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if modified < cutoff && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

pub fn prune_stale_hints(max_age: Duration) -> usize {
    prune_stale_hints_in(&crate::paths::sessions_dir(), max_age)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_name_avoids_reserved_overflow_and_collisions() {
        let con = safe_name("CON");
        assert!(!con.starts_with("CON."), "{con}");
        assert!(con.starts_with("s_CON_"), "{con}");

        let long = safe_name(&"a".repeat(400));
        assert!(long.len() < 80, "filename must be bounded: {}", long.len());

        // 原本都会被替换成 a_b 的两个不同 ID，加哈希后互不覆盖。
        assert_ne!(safe_name("a/b"), safe_name("a:b"));
        assert_ne!(safe_name("Abc"), safe_name("abc"));
    }

    #[test]
    fn save_and_load_hint_roundtrip_and_prune() {
        let dir = std::env::temp_dir().join(format!("agentbell-session-{}", uuid::Uuid::new_v4()));
        save_hint_in(&dir, "a/b:123", "修复测试", r"E:\work\demo").unwrap();
        let loaded = load_hint_in(&dir, "a/b:123").unwrap();
        assert_eq!(loaded.title, "修复测试");
        assert_eq!(loaded.cwd, r"E:\work\demo");

        // 刚写入的文件不应被 1 小时阈值清掉；0 秒阈值应被清理。
        assert_eq!(prune_stale_hints_in(&dir, Duration::from_secs(3600)), 0);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(prune_stale_hints_in(&dir, Duration::from_secs(0)), 1);
        assert!(load_hint_in(&dir, "a/b:123").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_hint_rejects_oversized_file() {
        let dir =
            std::env::temp_dir().join(format!("agentbell-session-big-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{}.json", safe_name("oversized")));
        let big_payload = format!(
            r#"{{"session_id":"oversized","title":"{}","cwd":"C:\\tmp","updated_at":"2026-12-19T00:00:00+08:00"}}"#,
            "x".repeat(300 * 1024)
        );
        std::fs::write(&path, big_payload).unwrap();
        assert!(load_hint_in(&dir, "oversized").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_hint_file_rejects_non_json_and_oversized() {
        let dir =
            std::env::temp_dir().join(format!("agentbell-session-read-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let txt = dir.join("hint.txt");
        let valid = r#"{"session_id":"s1","title":"ok","cwd":"C:\\tmp","updated_at":"2026-12-19T00:00:00+08:00"}"#;
        std::fs::write(&txt, valid).unwrap();
        assert!(read_hint_file(&txt).is_none());

        let ok = dir.join("hint.json");
        std::fs::write(&ok, valid).unwrap();
        assert_eq!(read_hint_file(&ok).unwrap().session_id, "s1");

        let big = dir.join("big.json");
        let big_payload = format!(
            r#"{{"session_id":"s2","title":"{}","cwd":"C:\\tmp","updated_at":"2026-12-19T00:00:00+08:00"}}"#,
            "y".repeat(300 * 1024)
        );
        std::fs::write(&big, big_payload).unwrap();
        assert!(read_hint_file(&big).is_none());

        let padded = dir.join("padded.json");
        let padded_payload = format!("{valid}{}", " ".repeat(300 * 1024));
        std::fs::write(&padded, padded_payload).unwrap();
        assert!(read_hint_file(&padded).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
