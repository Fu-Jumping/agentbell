pub mod autostart;
pub mod event;
pub mod handoff;
pub mod history_stats;
pub mod i18n;
pub mod ipc;
pub mod lang_pref;
pub mod mapping;
pub mod paths;
pub mod session;
pub mod termwin;
pub mod usage;
pub mod util;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
