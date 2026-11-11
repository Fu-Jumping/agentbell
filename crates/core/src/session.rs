use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionHint {
    pub session_id: String,
    pub title: String,
    pub cwd: String,
    pub updated_at: String,
}

fn safe_name(session: &str) -> String {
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

pub fn hint_path(session: &str) -> PathBuf {
    crate::paths::sessions_dir().join(format!("{}.json", safe_name(session)))
}

pub fn save_hint(session: &str, title: &str, cwd: &str) -> std::io::Result<()> {
    crate::paths::ensure_dirs()?;
    let hint = SessionHint {
        session_id: session.to_string(),
        title: title.to_string(),
        cwd: cwd.to_string(),
        updated_at: crate::util::now_iso(),
    };
    let data = serde_json::to_vec(&hint).map_err(std::io::Error::other)?;
    std::fs::write(hint_path(session), data)
}

pub fn load_hint(session: &str) -> Option<SessionHint> {
    let raw = std::fs::read(hint_path(session)).ok()?;
    serde_json::from_slice(&raw).ok()
}
