//! 常驻提醒指示器（4.2 边缘光晕 / 4.5 悬浮胶囊）。
//!
//! 与托盘角标（4.1）共用同一份常驻状态——待处理数、最高级别档、是否静音，
//! 三者构成「常驻指示器」的三档强度：托盘角标最轻 → 边缘光晕 → 悬浮胶囊最重。
//! 判定逻辑集中在 [`resident_tier`] 一处，托盘角标（state.rs）与这里都从它取值。
//!
//! - 边缘光晕：一个透明置顶、鼠标穿透的窗口盖满主屏工作区，页面里画四条
//!   8 像素光带缓缓呼吸；穿透不可用时整窗放弃（绝不拦鼠标）。
//! - 悬浮胶囊：停靠在设置选定角落（默认右下＝现状）的小胶囊窗口（不穿透、
//!   可点击），点开待处理列表；角落档见 settings::CapsulePosition。
//!
//! 两个窗口随程序启动创建并常驻隐藏；「全部确认后淡出」由页面播淡出动画、
//! 宿主到点再隐藏窗口，期间状态再变会作废这次隐藏（代数计数，见 state.rs 的
//! glow_epoch / capsule_epoch）——不留幽灵窗口，也不把刚来的提醒藏掉。

use crate::settings::CardScreen;
use crate::state::AppState;
use serde_json::json;
use std::sync::OnceLock;
use std::time::Duration;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

/// 悬浮胶囊的常驻逻辑尺寸（4.5 报告口径：约 140×36），平时只放「铃铛 + 数字」。
const CAPSULE_WIDTH: f64 = 140.0;
const CAPSULE_HEIGHT: f64 = 36.0;
/// 新提醒到达时短暂展开的宽度：放下「铃铛 + 数字 + 一行标题」再缩回。
const CAPSULE_EXPANDED_WIDTH: f64 = 340.0;
/// 展开停留时长：够读完一行标题，随后自动缩回常驻形态。
const CAPSULE_FLASH_MS: u64 = 3000;
/// 全部确认后的淡出动画时长：页面播完再藏窗口，动画不被硬切断。
const CAPSULE_FADE_MS: u64 = 400;
const GLOW_FADE_MS: u64 = 700;

/// 常驻指示的颜色档（4.2 报告口径：绿=完成、琥珀=待确认、红=出错；灰=静音，
/// 与托盘角标「灰」同一语义）。三件套共用这一份判定与配色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResidentTier {
    /// 完成档（绿）。完成通报从不进待处理清单，当前口径下 [`resident_tier`]
    /// 不会返回它；保留以对齐报告的四色口径，供后续「短暂提示」复用。
    #[allow(dead_code)]
    Completed,
    /// 待确认档（琥珀）。
    NeedsInput,
    /// 出错档（红）。
    Error,
    /// 静音/一键暂停档（灰，且页面端压低亮度）。
    Muted,
}

impl ResidentTier {
    /// 传给界面页面的档位名（页面按它取色）。
    pub fn key(self) -> &'static str {
        match self {
            Self::Completed => "green",
            Self::NeedsInput => "amber",
            Self::Error => "red",
            Self::Muted => "gray",
        }
    }

    /// 档位颜色（与托盘角标同源：琥珀/红/灰三色与 4.1 完全一致，绿为完成档）。
    pub fn color(self) -> [u8; 3] {
        match self {
            Self::Completed => [34, 197, 94],
            Self::NeedsInput => [245, 158, 11],
            Self::Error => [239, 68, 68],
            Self::Muted => [156, 163, 175],
        }
    }
}

/// 常驻档判定纯逻辑（三件套唯一判定源）：
/// - 没有待处理 → None（角标还原、光晕渐隐、胶囊淡出）；
/// - 静音/一键暂停中 → 灰（完全无声的更强一档，压过一切颜色）；
/// - 待处理里有出错档 → 红；
/// - 其余（只有待确认）→ 琥珀。
///
/// 完成档不在其中：完成通报几秒自动收起、不进清单，不会常驻点亮。
pub fn resident_tier(count: usize, has_error: bool, muted: bool) -> Option<ResidentTier> {
    if count == 0 {
        return None;
    }
    if muted {
        return Some(ResidentTier::Muted);
    }
    if has_error {
        return Some(ResidentTier::Error);
    }
    Some(ResidentTier::NeedsInput)
}

/// 胶囊数字文案：99 以上显示「99+」，与角标按 99 截断同一口径。
fn count_label(count: usize) -> String {
    if count > 99 {
        "99+".into()
    } else {
        count.to_string()
    }
}

// ---------------- 窗口创建 ----------------

/// 光晕窗口的穿透可用性：创建时设置一次，失败（极少见）就永久放弃光晕——
/// 宁可没有光晕，也绝不让一整块屏幕拦住鼠标。
static GLOW_CLICK_THROUGH_OK: OnceLock<bool> = OnceLock::new();

/// 创建两个常驻指示窗口（都隐藏待命）。创建失败只记流水账，不阻断启动——
/// 指示器是锦上添花的部件，少一个不该影响提醒主链路。
pub fn create_windows(app: &AppHandle) {
    if let Err(err) = create_glow_window(app) {
        crate::pipe::log(&format!("create glow window failed: {err}"));
    }
    if let Err(err) = create_capsule_window(app) {
        crate::pipe::log(&format!("create capsule window failed: {err}"));
    }
}

/// 边缘光晕窗口：透明置顶、不进任务栏、不抢焦点，盖满主屏工作区后整窗鼠标
/// 穿透（光带只是视觉信号，点上去直接穿过）。穿透设置若失败则永久停用光晕。
fn create_glow_window(app: &AppHandle) -> tauri::Result<()> {
    let lang = agentbell_core::lang_pref::current_lang();
    let window = WebviewWindowBuilder::new(app, "glow", WebviewUrl::App("glow.html".into()))
        .title(agentbell_core::i18n::t(
            agentbell_core::i18n::Key::GlowWindowTitle,
            lang,
        ))
        .inner_size(400.0, 300.0)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .focusable(false)
        .focused(false)
        .visible(false)
        .resizable(false)
        .shadow(false)
        .build()?;
    // 首选做法验证点：穿透由框架现成设置提供（Windows 上是 WS_EX_TRANSPARENT
    // + WS_EX_LAYERED，业界铺底层的标准穿透明窗机制）。设置失败即放弃光晕，
    // 不退回「挡住全屏」的危险形态；若真机仍发现光带挡操作，退路是换成四条边
    // 各自独立的 8 像素小窗（天然不挡中间区域，不需要穿透），届时只动这里。
    let ok = window.set_ignore_cursor_events(true).is_ok();
    crate::pipe::log(&format!("glow click-through enabled={ok}"));
    let _ = GLOW_CLICK_THROUGH_OK.set(ok);
    Ok(())
}

/// 悬浮胶囊窗口：常驻小窗（不穿透、可点击，停靠角落由设置决定，默认右下），
/// 同样不抢键盘焦点——点胶囊不该把用户正在打字的窗口顶掉。
fn create_capsule_window(app: &AppHandle) -> tauri::Result<()> {
    let lang = agentbell_core::lang_pref::current_lang();
    WebviewWindowBuilder::new(app, "capsule", WebviewUrl::App("capsule.html".into()))
        .title(agentbell_core::i18n::t(
            agentbell_core::i18n::Key::CapsuleWindowTitle,
            lang,
        ))
        .inner_size(CAPSULE_WIDTH, CAPSULE_HEIGHT)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .focusable(false)
        .focused(false)
        .visible(false)
        .resizable(false)
        .shadow(false)
        .build()?;
    Ok(())
}

// ---------------- 状态同步 ----------------

/// 按当前常驻状态刷新光晕与胶囊（托盘角标由 state.rs 的 refresh_tray 负责）。
/// 无界面句柄（单元测试、启动极早期）时整段跳过。
pub fn sync(state: &AppState) {
    sync_with(state, None);
}

/// 带新提醒闪烁的版本（提醒入账专用）：悬浮胶囊短暂展开一行标题再缩回。
pub fn sync_flash(state: &AppState, title: &str) {
    sync_with(state, Some(title));
}

fn sync_with(state: &AppState, flash_title: Option<&str>) {
    let Some(app) = state.app.get() else {
        return;
    };
    let (glow_on, capsule_on) = {
        let s = crate::state::lock_or_recover(&state.settings);
        (s.indicator_edge_glow, s.indicator_capsule)
    };
    let count = state.pending();
    let muted = state.muted_now();
    let tier = resident_tier(count, state.pending_has_error(), muted);

    sync_glow(app, state, glow_on, tier);
    sync_capsule(app, state, capsule_on, tier, count, muted, flash_title);
}

fn sync_glow(app: &AppHandle, state: &AppState, enabled: bool, tier: Option<ResidentTier>) {
    let Some(window) = app.get_webview_window("glow") else {
        return;
    };
    // 开关关闭，或穿透设置没成功：直接收起，不留幽灵窗口。
    if !enabled || GLOW_CLICK_THROUGH_OK.get().copied() != Some(true) {
        bump_epoch(&state.glow_epoch);
        let _ = window.hide();
        return;
    }
    match tier {
        Some(tier) => {
            // 展示前同步一次减弱动态档（第 7 波 reduce-motion）：启动那一刻的
            // 推送可能落在页面脚本加载完成之前；开着时光晕改为柔和常亮。
            crate::win::push_current_reduce_motion(state, &window);
            // 新状态到达：作废还挂着的「渐隐后隐藏」定时，重新点亮并盖满主屏。
            bump_epoch(&state.glow_epoch);
            let payload = json!({ "tier": tier.key() }).to_string();
            let _ = window.eval(format!(
                "window.agentbellGlow && window.agentbellGlow({payload});"
            ));
            crate::win::anchor_fullscreen_primary(&window);
        }
        None => {
            // 全部确认：页面先播渐隐动画，到点宿主再藏窗口；期间新提醒到达会
            // 把这次隐藏作废（代数变了），不会把刚亮起的光晕藏掉。
            let _ =
                window.eval("window.agentbellGlow && window.agentbellGlow({\"tier\":\"off\"});");
            schedule_glow_hide(state);
        }
    }
}

fn normalize_flash_title(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|s| !s.is_empty())
}

fn sync_capsule(
    app: &AppHandle,
    state: &AppState,
    enabled: bool,
    tier: Option<ResidentTier>,
    count: usize,
    muted: bool,
    flash_title: Option<&str>,
) {
    let Some(window) = app.get_webview_window("capsule") else {
        return;
    };
    if !enabled {
        bump_epoch(&state.capsule_epoch);
        let _ = window.hide();
        return;
    }
    // 展示前同步一次主题、减弱动态与界面语言。
    crate::win::push_current_theme(state, &window);
    crate::win::push_current_reduce_motion(state, &window);
    crate::win::push_current_lang(state, &window);
    match tier {
        Some(tier) => {
            bump_epoch(&state.capsule_epoch);
            let flash = normalize_flash_title(flash_title);
            let payload = json!({
                "tier": tier.key(),
                "count": count_label(count),
                "muted": muted,
                "flash": flash,
            })
            .to_string();
            let _ = window.eval(format!(
                "window.agentbellCapsule && window.agentbellCapsule({payload});"
            ));
            if flash.is_some() {
                // 新提醒到达：短暂展开一行标题，到点缩回常驻形态。
                anchor_capsule(state, &window, CAPSULE_EXPANDED_WIDTH);
                schedule_capsule_shrink(state);
            } else {
                anchor_capsule(state, &window, CAPSULE_WIDTH);
            }
        }
        None => {
            let _ = window
                .eval("window.agentbellCapsule && window.agentbellCapsule({\"tier\":\"off\"});");
            schedule_capsule_hide(state);
        }
    }
}

/// 按给定宽度把胶囊摆到设置选定的屏幕角落（形态细节 2：右下/右上/左下/左上，
/// 默认右下＝现状；落在主屏、任务栏阴影区上方）。贴边间距与避让沿用
/// anchor_and_show 的现状写法（16 边距 + 九宫格公式），不另起一套。
/// 展开时以停靠角为锚生长，宽度不超过屏宽不会跑出屏幕。
/// 注：卡片默认也落右下角，弹卡期间会短暂盖住胶囊——卡片是更重的一档临时信号，
/// 几秒收起后胶囊自然露出，不额外错开位置（避让沿用现状写法）。
fn anchor_capsule(state: &AppState, window: &WebviewWindow, width: f64) {
    let pos = crate::state::lock_or_recover(&state.settings)
        .capsule_position
        .to_position();
    crate::win::anchor_and_show(window, width, CAPSULE_HEIGHT, pos, CardScreen::Primary);
}

fn bump_epoch(epoch: &std::sync::Mutex<u64>) {
    let mut epoch = crate::state::lock_or_recover(epoch);
    *epoch += 1;
}

// ---------------- 到点定时（缩回 / 淡出后隐藏） ----------------

/// 胶囊展开到点缩回：期间任何新的常驻状态变化都让这次缩回作废——
/// 新一轮 sync 已按最新状态把窗口摆好了。
fn schedule_capsule_shrink(state: &AppState) {
    let Some(this) = state.self_arc() else {
        return;
    };
    let epoch = next_epoch(&state.capsule_epoch);
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(CAPSULE_FLASH_MS)).await;
        if *crate::state::lock_or_recover(&this.capsule_epoch) != epoch {
            return;
        }
        if !crate::state::lock_or_recover(&this.settings).indicator_capsule {
            return;
        }
        if let Some(app) = this.app.get() {
            if let Some(window) = app.get_webview_window("capsule") {
                let _ = window
                    .eval("window.agentbellCapsuleShrink && window.agentbellCapsuleShrink();");
                anchor_capsule(&this, &window, CAPSULE_WIDTH);
            }
        }
    });
}

/// 胶囊全部确认后淡出：页面播完淡出动画再藏窗口。
fn schedule_capsule_hide(state: &AppState) {
    let Some(this) = state.self_arc() else {
        return;
    };
    let epoch = next_epoch(&state.capsule_epoch);
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(CAPSULE_FADE_MS)).await;
        if *crate::state::lock_or_recover(&this.capsule_epoch) != epoch {
            return;
        }
        if let Some(app) = this.app.get() {
            if let Some(window) = app.get_webview_window("capsule") {
                let _ = window.hide();
            }
        }
    });
}

/// 光晕全部确认后渐隐：同胶囊，动画播完再藏窗口。
fn schedule_glow_hide(state: &AppState) {
    let Some(this) = state.self_arc() else {
        return;
    };
    let epoch = next_epoch(&state.glow_epoch);
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(GLOW_FADE_MS)).await;
        if *crate::state::lock_or_recover(&this.glow_epoch) != epoch {
            return;
        }
        if let Some(app) = this.app.get() {
            if let Some(window) = app.get_webview_window("glow") {
                let _ = window.hide();
            }
        }
    });
}

fn next_epoch(epoch: &std::sync::Mutex<u64>) -> u64 {
    let mut epoch = crate::state::lock_or_recover(epoch);
    *epoch += 1;
    *epoch
}

// ---------------- 界面命令 ----------------

/// 胶囊点击：打开主界面「列表 · 待处理」页签（三区工作台）——与托盘菜单
/// 「待处理列表」同一入口（4.5）；旧列表视图已被主界面承接，胶囊不再弹它。
#[tauri::command]
pub fn capsule_open_list(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, std::sync::Arc<AppState>>,
) -> Result<(), String> {
    crate::win::require_window_label(&window, "capsule")?;
    state.open_pending_list();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---------------- 常驻档判定（三件套唯一判定源） ----------------

    #[test]
    fn resident_tier_off_when_nothing_pending() {
        assert_eq!(resident_tier(0, false, false), None, "全部确认后归零");
        assert_eq!(resident_tier(0, true, false), None, "没有待处理就不亮");
        assert_eq!(resident_tier(0, false, true), None, "静音且清零同样不亮");
    }

    #[test]
    fn resident_tier_muted_beats_colors() {
        assert_eq!(
            resident_tier(3, true, true),
            Some(ResidentTier::Muted),
            "静音压过出错红"
        );
        assert_eq!(
            resident_tier(3, false, true),
            Some(ResidentTier::Muted),
            "静音压过待确认琥珀"
        );
    }

    #[test]
    fn resident_tier_error_beats_needs_input() {
        assert_eq!(
            resident_tier(3, true, false),
            Some(ResidentTier::Error),
            "有出错档转红"
        );
        assert_eq!(
            resident_tier(3, false, false),
            Some(ResidentTier::NeedsInput),
            "只有待确认显琥珀"
        );
    }

    /// 完成档（绿）不进常驻判定：完成通报从不进待处理清单，只有待确认与
    /// 出错会常驻点亮；绿色留给报告四色口径的后续复用。
    #[test]
    fn resident_tier_never_returns_completed() {
        for count in [1usize, 5, 99, 100] {
            for has_error in [true, false] {
                for muted in [true, false] {
                    let tier = resident_tier(count, has_error, muted);
                    assert_ne!(tier, Some(ResidentTier::Completed));
                }
            }
        }
    }

    // ---------------- 档位配色（与托盘角标同源） ----------------

    #[test]
    fn tier_colors_match_tray_badge_palette() {
        // 琥珀/红/灰三色必须与 4.1 角标的取色逐字节一致，三件套看起来才是一套。
        assert_eq!(ResidentTier::NeedsInput.color(), [245, 158, 11]);
        assert_eq!(ResidentTier::Error.color(), [239, 68, 68]);
        assert_eq!(ResidentTier::Muted.color(), [156, 163, 175]);
        // 完成档的绿色与档位名一一对应，页面按 key 取色。
        assert_eq!(ResidentTier::Completed.color(), [34, 197, 94]);
        assert_eq!(ResidentTier::Completed.key(), "green");
        assert_eq!(ResidentTier::NeedsInput.key(), "amber");
        assert_eq!(ResidentTier::Error.key(), "red");
        assert_eq!(ResidentTier::Muted.key(), "gray");
    }

    // ---------------- 胶囊数字文案 ----------------

    #[test]
    fn capsule_count_label_caps_at_99() {
        assert_eq!(count_label(0), "0");
        assert_eq!(count_label(3), "3");
        assert_eq!(count_label(99), "99");
        assert_eq!(count_label(100), "99+", "99 以上与角标同一口径");
    }

    #[test]
    fn capsule_shrink_collapses_expanded_title() {
        let html = include_str!("../ui/capsule.html");
        assert!(
            html.contains("window.agentbellCapsuleShrink"),
            "capsule.html 应定义 window.agentbellCapsuleShrink"
        );
        assert!(
            html.contains("pill.classList.remove(\"expanded\")"),
            "capsule.html 缩回时应移除 expanded 类"
        );
        let src = include_str!("indicators.rs");
        let shrink_section = src
            .split("fn schedule_capsule_shrink")
            .nth(1)
            .and_then(|s| s.split("fn schedule_capsule_hide").next())
            .expect("应包含 schedule_capsule_shrink 函数");
        assert!(
            shrink_section.contains("window.agentbellCapsuleShrink"),
            "schedule_capsule_shrink 应在缩窗前调用 window.agentbellCapsuleShrink"
        );
    }

    #[test]
    fn normalize_flash_title_ignores_blank_strings() {
        assert_eq!(normalize_flash_title(None), None);
        assert_eq!(normalize_flash_title(Some("")), None);
        assert_eq!(normalize_flash_title(Some("   \t\n ")), None);
        assert_eq!(normalize_flash_title(Some("  done  ")), Some("done"));
    }
}
