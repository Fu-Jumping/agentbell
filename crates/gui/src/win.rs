use crate::settings::{CardClickAction, CardScreen, Position, UiTheme};
use crate::state::{AppState, CardKind, CardView, MutexRecoverExt, Reminder};
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_notification::NotificationExt;

// ---------------- 单实例与窗口鉴权 ----------------

/// 限制命令只允许特定标签的窗口调用，防止越权访问。
pub(crate) fn require_window_label(window: &WebviewWindow, expected: &str) -> Result<(), String> {
    if window.label() == expected {
        Ok(())
    } else {
        Err("forbidden window".into())
    }
}

/// 仅允许主设置窗口调用敏感的设置/历史/控制命令，防止其他只读展示窗口越权调用。
pub(crate) fn require_settings_window(window: &WebviewWindow) -> Result<(), String> {
    require_window_label(window, "settings")
}

#[cfg(windows)]
static SINGLE_INSTANCE_HANDLE: std::sync::atomic::AtomicIsize =
    std::sync::atomic::AtomicIsize::new(0);

#[cfg(windows)]
pub fn acquire_single_instance() -> bool {
    use std::sync::atomic::Ordering;
    use std::time::Duration;
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;

    let name = HSTRING::from(agentbell_core::paths::instance_name());
    // 上一个实例收到 quit 后释放互斥量需要一点时间：每次重试前必须关闭已有句柄，否则自身会一直占住互斥量！
    for _ in 0..10 {
        match unsafe { CreateMutexW(None, false, &name) } {
            Ok(handle) => {
                let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
                if !already {
                    SINGLE_INSTANCE_HANDLE.store(handle.0 as isize, Ordering::SeqCst);
                    return true;
                }
                unsafe {
                    let _ = CloseHandle(handle);
                }
                std::thread::sleep(Duration::from_millis(300));
            }
            Err(_) => return false,
        }
    }
    false
}

#[cfg(windows)]
pub fn release_single_instance() {
    use std::sync::atomic::Ordering;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    let raw = SINGLE_INSTANCE_HANDLE.swap(0, Ordering::SeqCst);
    if raw != 0 {
        unsafe {
            let _ = CloseHandle(HANDLE(raw as *mut core::ffi::c_void));
        }
    }
}

/// Unix：用 flock 文件锁实现单实例（进程正常退出或崩溃都由内核自动释放，不再锁死 24 小时）。
#[cfg(unix)]
static SINGLE_INSTANCE_FILE: std::sync::OnceLock<std::sync::Mutex<Option<std::fs::File>>> =
    std::sync::OnceLock::new();

#[cfg(unix)]
pub fn acquire_single_instance() -> bool {
    use std::io::Write;
    use std::os::unix::io::AsRawFd;

    extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }
    const LOCK_EX: i32 = 2;
    const LOCK_NB: i32 = 4;

    let path = agentbell_core::paths::lock_path();
    let _ = agentbell_core::paths::ensure_dirs();
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(&path)
    else {
        return false;
    };
    let locked = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) } == 0;
    if !locked {
        return false;
    }
    let _ = file.set_len(0);
    let _ = file.write_all(std::process::id().to_string().as_bytes());
    let slot = SINGLE_INSTANCE_FILE.get_or_init(|| std::sync::Mutex::new(None));
    *crate::state::lock_or_recover(slot) = Some(file);
    true
}

#[cfg(unix)]
pub fn release_single_instance() {
    if let Some(slot) = SINGLE_INSTANCE_FILE.get() {
        let _ = crate::state::lock_or_recover(slot).take();
    }
    let _ = std::fs::remove_file(agentbell_core::paths::lock_path());
}

// ---------------- 窗口与托盘 ----------------

pub fn create_card_window(app: &AppHandle) -> tauri::Result<()> {
    WebviewWindowBuilder::new(app, "card", WebviewUrl::App("index.html".into()))
        .title("AgentBell")
        .inner_size(380.0, 178.0)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        .visible(false)
        .resizable(false)
        .shadow(false)
        .build()?;
    Ok(())
}

pub fn create_tray(app: &AppHandle, state: Arc<AppState>) -> tauri::Result<()> {
    // 启动即按当前生效语言建菜单（第 2 波三语）：换语言时 apply_language
    // 会调度回主线程重建菜单与悬停提示。
    let lang = state.effective_language();
    let menu = build_tray_menu(app, lang)?;

    let tray_state = state.clone();
    let mut builder = TrayIconBuilder::new()
        .tooltip("AgentBell")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "quit" => app.exit(0),
            "test" => tray_state.emit_test(),
            "show" => tray_state.show_last(),
            "list" => tray_state.open_pending_list(),
            "history" => tray_state.open_history(),
            "wake_snoozed" => {
                tray_state.wake_snoozed_by_id(None, crate::state::UiSource::Card);
            }
            "mute30" => {
                tray_state.mute_for_minutes(30);
            }
            "mute60" => {
                tray_state.mute_for_minutes(60);
            }
            "mute180" => {
                tray_state.mute_for_minutes(180);
            }
            "unmute" => {
                tray_state.mute_for_minutes(0);
            }
            "pause" => {
                tray_state.toggle_pause();
            }
            // 会议模式时长三档（本次任务 5）：按点到的时长开启/重新计时。
            "meeting30" => {
                tray_state.start_meeting_mode(30);
            }
            "meeting60" => {
                tray_state.start_meeting_mode(60);
            }
            "meeting120" => {
                tray_state.start_meeting_mode(120);
            }
            "meeting_off" => {
                tray_state.cancel_meeting_mode();
            }
            "settings" => open_main(app, None, None),
            _ => {}
        });

    let click_state = state.clone();
    builder = builder.on_tray_icon_event(move |_tray, event| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            // 左键动作可配置（第 4 波）：默认「智能切换」沿用改动前写死的规则
            // （多条待处理开列表、否则显示最后一条）；其余档固定走单一入口，
            // 与托盘菜单点了对应项完全一样。
            let action = click_state.settings.lock_safe().tray_click_action;
            match tray_click_target(action, click_state.pending()) {
                TrayClickTarget::ShowLast => click_state.show_last(),
                TrayClickTarget::PendingList => click_state.open_pending_list(),
                TrayClickTarget::History => click_state.open_history(),
                TrayClickTarget::TogglePause => {
                    click_state.toggle_pause();
                }
                TrayClickTarget::Settings => {
                    // 与托盘菜单「主界面」同一入口：已开着就聚焦，没开就按
                    // 记忆落点新建（概览/列表/设置三区工作台）。
                    if let Some(app) = click_state.app.get() {
                        open_main(app, None, None);
                    }
                }
            }
        }
    });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
        // 缓存默认图标的像素副本：托盘角标（4.1）在它上面叠加重画后换图。
        let _ = state
            .tray_base_icon
            .set((icon.rgba().to_vec(), icon.width(), icon.height()));
    }

    let tray = builder.build(app)?;
    let _ = state.tray.set(tray);
    Ok(())
}

/// 托盘右键菜单的全部文字（第 2 波三语）：按传入语言从静态词典取词。
/// 菜单项编号（id）三语一致——点击处理只认编号，与显示文字无关。
fn build_tray_menu(
    app: &AppHandle,
    lang: agentbell_core::i18n::Lang,
) -> tauri::Result<Menu<tauri::Wry>> {
    use agentbell_core::i18n::{t, Key};
    use tauri::menu::Submenu;

    let test = MenuItem::with_id(app, "test", t(Key::TrayTest, lang), true, None::<&str>)?;
    let show = MenuItem::with_id(app, "show", t(Key::TrayShowLast, lang), true, None::<&str>)?;
    let list = MenuItem::with_id(
        app,
        "list",
        t(Key::TrayPendingList, lang),
        true,
        None::<&str>,
    )?;
    // 历史提醒（4.6 第一步）：回看本机留底的过往提醒，条目可点击回到对应对话。
    let history = MenuItem::with_id(
        app,
        "history",
        t(Key::TrayHistory, lang),
        true,
        None::<&str>,
    )?;
    let wake_snoozed = MenuItem::with_id(
        app,
        "wake_snoozed",
        t(Key::TrayWakeSnoozed, lang),
        true,
        None::<&str>,
    )?;
    let unmute = MenuItem::with_id(app, "unmute", t(Key::TrayUnmute, lang), true, None::<&str>)?;
    let m30 = MenuItem::with_id(app, "mute30", t(Key::TrayMute30, lang), true, None::<&str>)?;
    let m60 = MenuItem::with_id(app, "mute60", t(Key::TrayMute60, lang), true, None::<&str>)?;
    let m180 = MenuItem::with_id(
        app,
        "mute180",
        t(Key::TrayMute180, lang),
        true,
        None::<&str>,
    )?;
    // 一键暂停（不限时）：点一下静音、再点一下恢复，不受固定时长约束（2.6）。
    let pause = MenuItem::with_id(
        app,
        "pause",
        t(Key::TrayPauseResume, lang),
        true,
        None::<&str>,
    )?;
    let mute_menu = Submenu::with_items(
        app,
        t(Key::TrayMute, lang),
        true,
        &[&m30, &m60, &m180, &pause, &unmute],
    )?;
    // 会议模式（本次任务 5 + 三区工作台）：时长三档 30 分钟/1 小时/2 小时
    // （第三档 120 分钟），菜单文字带时长；开启中点别的时长即换时长重新计时，
    // 提前结束走菜单里的「关闭会议模式」。到点自动恢复（3.7）。
    let meeting30 = MenuItem::with_id(
        app,
        "meeting30",
        t(Key::TrayMeeting30, lang),
        true,
        None::<&str>,
    )?;
    let meeting60 = MenuItem::with_id(
        app,
        "meeting60",
        t(Key::TrayMeeting60, lang),
        true,
        None::<&str>,
    )?;
    let meeting120 = MenuItem::with_id(
        app,
        "meeting120",
        t(Key::TrayMeeting120, lang),
        true,
        None::<&str>,
    )?;
    let meeting_off = MenuItem::with_id(
        app,
        "meeting_off",
        t(Key::TrayMeetingOff, lang),
        true,
        None::<&str>,
    )?;
    let meeting_menu = Submenu::with_items(
        app,
        t(Key::TrayMeeting, lang),
        true,
        &[&meeting30, &meeting60, &meeting120, &meeting_off],
    )?;
    // 托盘「主界面」（三区工作台）：打开主界面窗口（概览/列表/设置三区工作台），
    // 已开着就聚焦，没开就按上次停留的落点新建。
    let settings_item = MenuItem::with_id(
        app,
        "settings",
        t(Key::TrayMainUi, lang),
        true,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", t(Key::TrayQuit, lang), true, None::<&str>)?;
    Menu::with_items(
        app,
        &[
            &test,
            &show,
            &list,
            &history,
            &wake_snoozed,
            &mute_menu,
            &meeting_menu,
            &settings_item,
            &quit,
        ],
    )
}

// ---------------- 语言切换联动（第 2 波多语言） ----------------

/// 界面语言变化后的联动（设置保存路径调用）：重建托盘右键菜单并同步刷新
/// 悬停提示、刷新所有常驻窗口标题、向已开的窗口推送新语言
/// （window.agentbellLang），并把正挂在屏上的卡片/列表/遮罩按新语言重推。
///
/// 托盘与窗口标题属于界面主线程的界面资源，整套联动调度回主线程执行
/// （run_on_main_thread）：改动沿「保存设置」这条路进来，本身就在界面线程，
/// 调度是幂等的空转；从后台路径进来（未来如果有）也能安全落地。窗口还没
/// 创建（启动极早期）或托盘不存在时各自跳过，不影响其余步骤。
pub fn apply_language(state: &AppState) {
    // 拿自有所有权的应用句柄（OnceLock 里的引用借的是 state 参数，跟不进
    // 调度到主线程的 'static 闭包；AppHandle 是引用计数的句柄，克隆零成本）。
    let Some(app) = state.app.get().cloned() else {
        return;
    };
    let lang = state.effective_language();
    let code = lang.code().to_string();

    // 整套联动（重建托盘、刷新标题、推送窗口、重推挂屏视图）都放进主线程
    // 回调；后台状态从应用句柄托管的应用状态里取自有所有权的 Arc，闭包
    // 不借用函数参数。
    let run_app = app.clone();
    let run = move || {
        let Some(state) = run_app
            .try_state::<Arc<AppState>>()
            .map(|s| s.inner().clone())
        else {
            return;
        };
        // 1. 重建托盘菜单并刷新悬停提示（tooltip 保持纯品牌 AgentBell，
        //    三语一致，重建即同步刷新）。
        if let Some(tray) = state.tray.get() {
            match build_tray_menu(&run_app, lang) {
                Ok(menu) => {
                    let _ = tray.set_menu(Some(menu));
                    state.refresh_tray();
                }
                Err(err) => crate::pipe::log(&format!("apply_language: rebuild tray menu: {err}")),
            }
        }
        // 2. 刷新常驻窗口标题：主界面与卡片窗口保持纯品牌 AgentBell 不加
        //    后缀；遮罩、悬浮胶囊与边缘光晕的窗口标题按语言换（第 3 波把
        //    胶囊与光晕两扇也补齐）。
        if let Some(window) = run_app.get_webview_window("mask") {
            let _ = window.set_title(agentbell_core::i18n::t(
                agentbell_core::i18n::Key::MaskWindowTitle,
                lang,
            ));
        }
        if let Some(window) = run_app.get_webview_window("capsule") {
            let _ = window.set_title(agentbell_core::i18n::t(
                agentbell_core::i18n::Key::CapsuleWindowTitle,
                lang,
            ));
        }
        if let Some(window) = run_app.get_webview_window("glow") {
            let _ = window.set_title(agentbell_core::i18n::t(
                agentbell_core::i18n::Key::GlowWindowTitle,
                lang,
            ));
        }
        // 3. 向已开的窗口推送新语言：卡片、遮罩、胶囊、光晕与主界面
        //    （settings）。页面脚本还没加载完时推送静默丢弃，展示路径会补推。
        for name in ["card", "mask", "capsule", "glow", "settings"] {
            if let Some(window) = run_app.get_webview_window(name) {
                push_lang_once(&window, &code);
            }
        }
        // 4. 挂在屏上的提醒按新语言重推：按卡片窗口此刻的视图形态分发——
        //    完整卡片与细横条重画最后一条（重走展示路径，防窥脱敏与形态
        //    判断照旧）；旧列表视图整表重推；历史回看整表重推；遮罩正挂着
        //    按新语言重画（数据按遮的 id 从待处理清单找回原始数据）。
        let view = *state.card_view.lock_safe();
        match view {
            CardView::Card | CardView::Bar => {
                if let Some(reminder) = state.last.lock_safe().clone() {
                    show_reminder_in(&state, &reminder, false);
                }
            }
            CardView::List => show_pending_list(&state),
            CardView::History => show_history(&state),
            CardView::Hidden => {}
        }
        if let Some(mask_id) = state.mask_shown.lock_safe().clone() {
            if let Some(reminder) = state
                .pending_items()
                .iter()
                .find(|reminder| reminder.id == mask_id)
                .cloned()
            {
                show_mask(&state, &reminder);
            }
        };
    };
    if let Err(err) = app.run_on_main_thread(run) {
        crate::pipe::log(&format!("apply_language: schedule main thread: {err}"));
    }
}

/// 托盘左键点击落到的动作（第 4 波 tray-left-click-action）：纯判定结果，
/// 真正执行由托盘事件回调按它分发到既有入口（列表/卡片/历史/设置/暂停切换）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayClickTarget {
    /// 显示最后一条卡片（显式查看，完整卡片）。
    ShowLast,
    /// 打开待处理列表。
    PendingList,
    /// 打开历史记录。
    History,
    /// 打开设置。
    Settings,
    /// 暂停/恢复切换。
    TogglePause,
}

/// 托盘左键点击动作的判定（纯逻辑，测试覆盖）：智能切换档沿用改动前写死的
/// 规则——待处理 2 条及以上开列表，否则显示最后一条；其余档固定走单一入口，
/// 不看待处理数量。
pub fn tray_click_target(
    action: crate::settings::TrayClickAction,
    pending_count: usize,
) -> TrayClickTarget {
    use crate::settings::TrayClickAction;
    match action {
        TrayClickAction::Smart => {
            if pending_count >= 2 {
                TrayClickTarget::PendingList
            } else {
                TrayClickTarget::ShowLast
            }
        }
        TrayClickAction::PendingList => TrayClickTarget::PendingList,
        TrayClickAction::History => TrayClickTarget::History,
        TrayClickAction::Settings => TrayClickTarget::Settings,
        TrayClickAction::TogglePause => TrayClickTarget::TogglePause,
    }
}

// ---------------- 防窥模式（第 3 波 card-privacy-hide-details） ----------------

/// 防窥模式下项目名一栏显示的占位：让人一眼看出「这里本来有项目名、被藏起来了」，
/// 不含任何工作信息。正文详情直接清空——页面已有空格隐藏的现成处理。
/// 保留简中常量不破旧测试；发往窗口前由 [`localized_display`] 按当前语言
/// 换成「已隐藏 / 已隱藏 / Hidden」。
pub const PRIVACY_PROJECT_PLACEHOLDER: &str = "已隐藏";

/// 防窥模式的展示脱敏（纯逻辑，测试覆盖）：开启时返回一份只把正文详情清空、
/// 项目名换成占位的副本——助手名、提醒类型、对话标题、级别、跳转落点、重复
/// 计数全部原样，确认、跳转、留底与语音都拿原始数据，展示层换掉的只是给人看
/// 的那两个格子；并给副本带上明确的脱敏标记 privacy_masked（第 2 波三语协同，
/// 页面据此知道这一屏是脱敏形态）。关闭（默认）时返回与原数据逐字段一致的
/// 副本（现状行为，不带标记）。历史留底与托盘「显示最后一条」的显式查看
/// 不走这里，保持完整。
pub fn privacy_display_copy(reminder: &Reminder, hide: bool) -> Reminder {
    if !hide {
        return reminder.clone();
    }
    let mut copy = reminder.clone();
    copy.message = String::new();
    copy.project = PRIVACY_PROJECT_PLACEHOLDER.to_string();
    copy.privacy_masked = Some(true);
    copy
}

// ---------------- 出口翻译（第 2 波多语言） ----------------

/// 发往窗口前的现场翻译（纯逻辑，测试覆盖）：留底与清单里存的是简中原文
/// （占位词「本机 / 未命名项目 / 已隐藏 / 未命名对话」、占位助手名「通用 /
/// 智能体」、事件标签），展示副本按当前语言换成「已隐藏 / 已隱藏 / Hidden」
/// 等；真实项目目录名、助手品牌名、外部原文（说明正文）绝不机翻——工具
/// 确认带结构化字段时按语言重拼句式，参数与理由仍是外部原文；没有结构的
/// 旧数据原样保留 message。
pub fn localized_display(reminder: &Reminder, lang: agentbell_core::i18n::Lang) -> Reminder {
    use agentbell_core::i18n::{
        translate_agent_name, translate_event_label, translate_project, translate_title,
    };
    let mut copy = reminder.clone();
    copy.agent_name = translate_agent_name(lang, &reminder.agent_name);
    copy.event_label = translate_event_label(lang, &reminder.event_label);
    copy.title = translate_title(lang, &reminder.title);
    if let Some(translated) = translate_project(lang, &reminder.project) {
        copy.project = translated.to_string();
    }
    copy.message = agentbell_core::i18n::localize_message(
        lang,
        &reminder.message,
        reminder.tool_confirm.as_ref(),
    );
    copy
}

/// 按当前语言给出弹窗展示数据：防窥脱敏（若开着）→ 现场翻译，两步合成。
/// 展示链路统一走这里，切换语言后重推的数据同样经它换新。
fn localized_for_window(state: &AppState, reminder: &Reminder) -> Reminder {
    let lang = state.effective_language();
    let hide = crate::state::lock_or_recover(&state.settings).privacy_hide_details;
    localized_display(&privacy_display_copy(reminder, hide), lang)
}

/// 把当前生效语言推给单个网页窗口（页面侧 agentbellLang，第 2 波）：
/// 页面脚本还没定义处理函数（刚启动、仍在加载）时静默跳过——主界面每次
/// 新建打开与展示路径都会再补推，不会永久丢档。
fn push_lang_once(window: &WebviewWindow, code: &str) {
    let _ = window.eval(format!(
        "window.agentbellLang && window.agentbellLang(\"{code}\");"
    ));
}

/// 按当前设置把生效语言推给一扇窗口：展示路径在弹出前各补一次，堵住
/// 「启动推送早于页面脚本加载完成」的丢档窗口（与主题推送同一做法）。
pub fn push_current_lang(state: &AppState, window: &WebviewWindow) {
    let code = state.effective_language().code().to_string();
    push_lang_once(window, &code);
}

// ---------------- 弹窗密度（第 3 波 card-density） ----------------

/// 把当前设置的弹窗密度档推给卡片窗口：页面据此切 html[data-density] 的整组
/// 字号与行距样式。网页窗口随启动创建并常驻，隐藏时同样收得到推送——换档
/// 即时生效，无需重启；页面脚本还没定义处理函数（刚启动、仍在加载）时静默
/// 跳过，随后的展示路径会再补推一次，不会永久丢档。
pub fn apply_card_density(state: &AppState) {
    let Some(app) = state.app.get() else {
        return;
    };
    let Some(window) = app.get_webview_window("card") else {
        return;
    };
    let name = state.settings.lock_safe().card_density.page_name();
    push_density_once(&window, name);
    // 挂着的卡片此刻真的显示在屏幕上时，让页面按新档重排量高并回调 resize_card，
    // 宿主据此按新宽度与高度上限重新安放；隐藏时不触发——量高回调的落窗路径
    // 会顺带把窗口亮出来，不该在没卡的时候凭空弹一扇空窗。
    if card_visible(&window) {
        let _ = window.eval("window.agentbellDensityFit && window.agentbellDensityFit();");
    }
}

/// 把密度档推给单个卡片窗口（页面侧 agentbellDensity）。
fn push_density_once(window: &WebviewWindow, name: &str) {
    let _ = window.eval(format!(
        "window.agentbellDensity && window.agentbellDensity(\"{name}\");"
    ));
}

/// 展示路径在弹出前补推一次密度档：堵住「启动推送早于页面脚本加载完成」的
/// 丢档窗口，与主题推送（push_current_theme）同一做法。
pub fn push_current_density(state: &AppState, window: &WebviewWindow) {
    let name = state.settings.lock_safe().card_density.page_name();
    push_density_once(window, name);
}

pub fn show_reminder(state: &AppState, reminder: &Reminder) {
    show_reminder_in(state, reminder, false);
}

/// 显式查看（托盘/命令行「显示最后一条」）：无论设置选了哪种提示形式都用
/// 完整卡片——用户点了就是要看全，几秒的细条不够细读，也不带倒计时。
pub fn show_reminder_full(state: &AppState, reminder: &Reminder) {
    show_reminder_in(state, reminder, true);
}

fn show_reminder_in(state: &AppState, reminder: &Reminder, force_card: bool) {
    // 提醒形式选了「系统通知」（4.3）：实时提醒一律改发 Windows 系统通知，
    // 自绘卡片不再弹（照常入清单、留底、计数，只是展示形式不同）。显式查看
    // （force_card：托盘「显示最后一条」）仍用完整卡片——点了就是要看全。
    if !force_card && state.uses_system_notification() {
        send_system_notification(state, reminder);
        return;
    }

    let Some(app) = state.app.get() else {
        crate::pipe::log("show_reminder: no app handle");
        return;
    };
    let Some(window) = app.get_webview_window("card") else {
        crate::pipe::log("show_reminder: card window missing");
        return;
    };

    // 展示前同步一次主题档：启动那一刻的推送可能落在页面脚本加载完成之前。
    push_current_theme(state, &window);
    // 弹窗密度档（第 3 波）同理补推：页面字号与行距按它切整组样式。
    push_current_density(state, &window);
    // 减弱动态档（第 7 波）同理补推：页面按它取消弹跳与脉冲等动画。
    push_current_reduce_motion(state, &window);
    // 界面语言（第 2 波）同理补推：页面按它切整组文案。
    push_current_lang(state, &window);

    // 新卡片上屏即复位「知道了」的二次确认态（本次任务 2）：按钮文字由页面
    // 重画还原，宿主侧的武装状态一并清掉，确认窗口不从旧卡片串到新卡片。
    state.reset_ack_arm();

    // 防窥模式（第 3 波）：实时提醒的展示数据换成脱敏副本（正文与项目名隐藏）；
    // 显式查看（force_card，托盘「显示最后一条」）保持完整——点了就是要看全。
    // 第 2 波：展示数据再按当前语言现场翻译（占位词、占位助手名与事件标签；
    // 真实项目目录名与外部原文绝不机翻），切语言重推同走此路径换新文案。
    let shown = if force_card {
        localized_display(reminder, state.effective_language())
    } else {
        localized_for_window(state, reminder)
    };
    let payload = serde_json::to_string(&shown).unwrap_or_else(|_| "null".into());

    // 普通级别（已完成/普通通报）可配置成屏幕底边的轻量提示条（4.4）：
    // 一行「助手名 + 事件 + 标题」，几秒后自动滑走；待确认与出错仍走完整卡片。
    if !force_card && state.uses_light_bar(reminder) {
        let _ = window.eval(format!(
            "window.agentbellShowBar && window.agentbellShowBar({payload});"
        ));
        let (bar_w, bar_h) = state.settings.lock_safe().card_density.bar_size();
        anchor_card(state, &window, bar_w, bar_h, CardKind::Bar);
        *state.card_view.lock_safe() = CardView::Bar;
        state.arm_bar_autohide(&reminder.id);
        return;
    }

    // 完整卡片。展示时把「多少秒后自动收起」一并带给界面（0 = 不收起），
    // 卡片底部的倒计时细条据此对齐真实的收起时刻；显式查看时不收起也不倒计时。
    let auto = if force_card {
        0
    } else {
        state.auto_hide_secs_for(reminder)
    };
    let opts = serde_json::json!({ "autoHideSecs": auto }).to_string();
    let _ = window.eval(format!(
        "window.agentbellShow && window.agentbellShow({payload}, {opts});"
    ));

    // 弹窗密度档（第 3 波）：卡片窗口的宽度与起步高按档联动；实际高度由页面
    // 量好后经 resize_card 修正。标准档与改动前写死的 380×178 完全一致。
    let (card_w, card_h) = state.settings.lock_safe().card_density.card_size();
    anchor_card(state, &window, card_w, card_h, CardKind::Card);
    *state.card_view.lock_safe() = CardView::Card;
}

/// 按展示形态摆放卡片窗口，并记住这次用的尺寸与形态（换位置时按它重新安放）：
/// 完整卡片按用户设置的位置；轻量提示条固定贴屏幕底边居中——细条的设计就是
/// 底边的一行通报，不随九宫格位置设置跑。
fn anchor_card(
    state: &AppState,
    window: &WebviewWindow,
    logical_w: f64,
    logical_h: f64,
    kind: CardKind,
) {
    *state.card_size.lock_safe() = (logical_w, logical_h);
    *state.card_kind.lock_safe() = kind;
    let (pos, screen) = {
        let s = state.settings.lock_safe();
        let pos = match kind {
            CardKind::Card => s.position,
            CardKind::Bar => Position::BottomCenter,
        };
        (pos, s.card_screen)
    };
    anchor_and_show(window, logical_w, logical_h, pos, screen);
}

/// 设置里换了弹窗位置：卡片正挂在屏幕上就立刻挪过去，没显示时保持不动。
/// 这样切换位置马上能看到效果，不用再发一条测试提醒去确认。
pub fn reanchor_card(state: &AppState) {
    let Some(app) = state.app.get() else {
        return;
    };
    let Some(window) = app.get_webview_window("card") else {
        return;
    };
    if !card_visible(&window) {
        return;
    }
    let (w, h) = *state.card_size.lock_safe();
    let kind = *state.card_kind.lock_safe();
    anchor_card(state, &window, w, h, kind);
}

/// 卡片此刻是否真的显示在屏幕上。卡片既可能被 Tauri 的 hide() 藏起来，
/// 也可能被 Win32 的 ShowWindow(SW_HIDE) 藏起来，IsWindowVisible 两种都认。
fn card_visible(window: &WebviewWindow) -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;

        match hwnd_of(window) {
            Some(hwnd) => unsafe { IsWindowVisible(hwnd).as_bool() },
            None => false,
        }
    }
    #[cfg(not(windows))]
    {
        window.is_visible().unwrap_or(false)
    }
}

// ---------------- 设置窗口 ----------------

/// 设置窗口默认与最小的内容尺寸（逻辑像素）：按标准桌面设置窗口的规格放大，
/// 可自由缩放、最小化、最大化，内容区自己滚动（不再按内容量回调改窗口高度）。
const SETTINGS_DEFAULT_SIZE: (f64, f64) = (960.0, 680.0);
const SETTINGS_MIN_SIZE: (f64, f64) = (800.0, 560.0);

// ---------------- 主界面的一级视图与页签（三区工作台） ----------------

/// 主界面的一级视图（三区工作台，产品决定 1）：概览 / 列表 / 设置。
/// 取值标记在页面的 data-view 上，与设置分类页的 data-page 名单互不混用。
pub const MAIN_VIEW_IDS: [&str; 3] = ["overview", "list", "settings"];

/// 「列表」视图的页签（产品决定 2）：待处理 / 历史记录 / 按助手与项目。
pub const MAIN_TAB_IDS: [&str; 3] = ["pending", "history", "agents"];

/// 一级视图的无效值回落档（产品决定 8：重启后回默认首页「概览」）。
pub const MAIN_DEFAULT_VIEW: &str = "overview";
/// 列表页签的无效值回落档（默认「待处理」）。
pub const MAIN_DEFAULT_TAB: &str = "pending";

/// 校验一级视图名：名单里的原样返回，其余（旧值、手改、空串）一律回「概览」。
pub fn normalize_main_view(view: &str) -> &'static str {
    MAIN_VIEW_IDS
        .iter()
        .find(|candidate| **candidate == view)
        .copied()
        .unwrap_or(MAIN_DEFAULT_VIEW)
}

/// 校验列表页签名：名单里的原样返回，其余一律回「待处理」。
pub fn normalize_main_tab(tab: &str) -> &'static str {
    MAIN_TAB_IDS
        .iter()
        .find(|candidate| **candidate == tab)
        .copied()
        .unwrap_or(MAIN_DEFAULT_TAB)
}

/// 入口参数的统一清洗（纯逻辑，测试覆盖）：去前后空格、空串与全空白当
/// 「不指定」。与 check_open_args 的校验口径完全一致——校验放行的值，
/// 落点解析也按同一个意思处理，不会出现「校验说合法、落点却切回默认」。
pub fn clean_open_arg(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|s| !s.is_empty())
}

/// 主界面落点解析（纯逻辑，测试覆盖）：把外部入口指定的视图/页签与记忆合并，
/// 算出打开后应停留的位置。入口参数先按 clean_open_arg 清洗（去前后空格、
/// 空串当「不指定」，与 check_open_args 同一口径），再按规则落位：
/// - 视图与页签都给了：以给定为准；
/// - 只给页签不给视图：按「打开列表」处理（页签只在列表视图里有意义）；
/// - 视图为列表、没给页签：上次就停在列表时沿用上次页签，否则回默认「待处理」；
/// - 视图不是列表：页签一律回默认（页签不适用）；
/// - 什么都没给（含空串、全空白）：维持上次停留的落点（托盘「主界面」就是
///   这种纯聚焦入口）。
pub fn resolve_main_target(
    want_view: Option<&str>,
    want_tab: Option<&str>,
    memory_view: &str,
    memory_tab: &str,
) -> (String, String) {
    let want_view = clean_open_arg(want_view);
    let want_tab = clean_open_arg(want_tab);
    let view = match want_view {
        Some(v) => normalize_main_view(v).to_string(),
        None if want_tab.is_some() => MAIN_VIEW_IDS[1].to_string(),
        None => normalize_main_view(memory_view).to_string(),
    };
    let tab = if view == "list" {
        match want_tab {
            Some(t) => normalize_main_tab(t).to_string(),
            None if memory_view == "list" => normalize_main_tab(memory_tab).to_string(),
            None => MAIN_DEFAULT_TAB.to_string(),
        }
    } else {
        MAIN_DEFAULT_TAB.to_string()
    };
    (view, tab)
}

/// 指令通道 open 参数的合法性检查（五语本地化版本）。
pub fn check_open_args_lang(
    view: Option<&str>,
    tab: Option<&str>,
    lang: agentbell_core::i18n::Lang,
) -> Result<(), String> {
    use agentbell_core::i18n::{t1, Key};
    if let Some(value) = view.map(str::trim).filter(|s| !s.is_empty()) {
        if !MAIN_VIEW_IDS.contains(&value) {
            return Err(t1(Key::PipeBadOpenView, lang, value));
        }
    }
    if let Some(value) = tab.map(str::trim).filter(|s| !s.is_empty()) {
        if !MAIN_TAB_IDS.contains(&value) {
            return Err(t1(Key::PipeBadOpenTab, lang, value));
        }
    }
    Ok(())
}

/// 指令通道 open 参数的合法性检查（简中默认入口，兼容既有测试）。
#[cfg(test)]
pub fn check_open_args(view: Option<&str>, tab: Option<&str>) -> Result<(), String> {
    check_open_args_lang(view, tab, agentbell_core::i18n::Lang::ZhCn)
}

/// 设置窗口的记忆（只在本次运行期间，不落盘）：关掉重开按它恢复上次的样子，
/// 程序重启回默认首页「概览 · 待处理 · 常规」（产品决定 8）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsWinMemory {
    /// 上次关闭且没最大化、没最小化时的窗口外框矩形（x, y, 宽, 高，物理像素）。
    /// 最大化状态下关闭只记「上次是最大化」，矩形沿用更早的记录。
    pub rect: Option<(i32, i32, u32, u32)>,
    /// 上次关闭时是否最大化。
    pub maximized: bool,
    /// 上次停留的分类页（取值见 settings::SETTINGS_PAGE_IDS）。
    pub page: String,
    /// 上次停留的一级视图（取值见 MAIN_VIEW_IDS）。
    pub view: String,
    /// 上次停留的列表页签（取值见 MAIN_TAB_IDS）。
    pub tab: String,
}

impl Default for SettingsWinMemory {
    fn default() -> Self {
        Self {
            rect: None,
            maximized: false,
            page: crate::settings::SETTINGS_PAGE_IDS[0].to_string(),
            view: MAIN_DEFAULT_VIEW.to_string(),
            tab: MAIN_DEFAULT_TAB.to_string(),
        }
    }
}

/// 把记忆中的设置窗口矩形和当前显示器列表比对，算出重开时该放的样子。
/// 与所有显示器都不相交（拔了屏、分辨率变小）或显示器列表为空时返回 None，
/// 调用方保持默认居中；相交则落在重叠最多的那块屏上：尺寸不超过该屏，左上角
/// 留在屏内，保证标题栏与关闭按钮点得到。
pub fn restore_settings_rect(
    saved: (i32, i32, u32, u32),
    monitors: &[(i32, i32, u32, u32)],
) -> Option<(i32, i32, u32, u32)> {
    /// 标题栏至少要留在屏内的宽与高（物理像素），保证拖得动、关得掉。
    const TITLE_MIN_VISIBLE: u32 = 120;
    const CAPTION_MIN_VISIBLE: u32 = 60;

    let (sx, sy, sw, sh) = saved;
    let (sx_end, sy_end) = (sx.saturating_add(sw as i32), sy.saturating_add(sh as i32));
    // 重叠面积最大的那块屏就是窗口「原来所在」的屏。
    let mut best: Option<(i64, (i32, i32, u32, u32))> = None;
    for &(mx, my, mw, mh) in monitors {
        let overlap_w = i64::from(sx_end.min(mx.saturating_add(mw as i32)) - sx.max(mx)).max(0);
        let overlap_h = i64::from(sy_end.min(my.saturating_add(mh as i32)) - sy.max(my)).max(0);
        let area = overlap_w * overlap_h;
        if area > 0 && best.map(|(prev, _)| area > prev).unwrap_or(true) {
            best = Some((area, (mx, my, mw, mh)));
        }
    }
    let (_, (mx, my, mw, mh)) = best?;
    let width = sw.min(mw);
    let height = sh.min(mh);
    let max_x = mx.saturating_add(mw.saturating_sub(TITLE_MIN_VISIBLE) as i32);
    let max_y = my.saturating_add(mh.saturating_sub(CAPTION_MIN_VISIBLE) as i32);
    Some((
        sx.clamp(mx, max_x.max(mx)),
        sy.clamp(my, max_y.max(my)),
        width,
        height,
    ))
}

/// 打开（或聚焦已存在的）主界面窗口。窗口内部标签仍是 "settings"、页面文件
/// 仍是 settings.html（不改名不拆文件）；窗口不带系统标题栏（自绘标题栏与
/// 界面连成一体，拖动、最小化、最大化、关闭都由页面自己负责）；新建时先
/// 隐藏着按记忆摆好大小、位置与最大化状态再显示，避免先按默认大小闪一下
/// 再跳到上次的位置；记忆位置已不在任何显示器上时按默认大小居中。
/// 新建后补推一次当前主题（G）：启动推送可能落在页面脚本加载完成之前。
pub fn open_settings(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    let built = WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("settings.html".into()))
        .title("AgentBell")
        .decorations(false)
        .inner_size(SETTINGS_DEFAULT_SIZE.0, SETTINGS_DEFAULT_SIZE.1)
        .min_inner_size(SETTINGS_MIN_SIZE.0, SETTINGS_MIN_SIZE.1)
        .center()
        .visible(false)
        .build();
    match built {
        Ok(window) => {
            restore_settings_window(app, &window);
            if let Some(state) = app.try_state::<Arc<AppState>>() {
                push_current_theme(state.inner().as_ref(), &window);
                // 主界面每次新建打开同步当前语言（第 2 波）：页面首屏直接按
                // 生效语言画，不先闪简中再切换。加载完成前的推送丢失由页面
                // 首屏读 get_settings_ui 的 effective_language 兜住。
                push_current_lang(state.inner().as_ref(), &window);
            }
            let _ = window.show();
            let _ = window.set_focus();
        }
        Err(err) => crate::pipe::log(&format!("open_main: {err}")),
    }
}

/// 打开主界面并落到目标位置（三区工作台的统一入口，产品决定 3/8）：
/// 给了目标视图/页签时先把它与记忆合并写进本次运行的落点记忆，再开窗
/// （或聚焦已开的窗口）并推一条 "goto" 刷新——页面收到后调用
/// get_settings_ui 读回记忆里的 view/tab/page 切过去。窗口未开时页面加载完
/// 会先问 get_settings_ui，直接落在记忆里刚写好的位置，不丢落点。
/// 旧入口（托盘菜单、悬浮胶囊、全局快捷键、设置页按钮、命令行）全部走这里；
/// 右下角角落卡片不受影响。视图与页签都不给时与 open_settings 相同：
/// 纯聚焦/新建，维持上次停留的落点，不推刷新。
pub fn open_main(app: &AppHandle, view: Option<&str>, tab: Option<&str>) {
    // 入口参数按与校验（check_open_args）同一口径清洗：去前后空格、空串当
    // 「不指定」——校验放行的「 list 」要落到列表，而不是被当无效值切回默认。
    let view = clean_open_arg(view);
    let tab = clean_open_arg(tab);
    // 目标落点先算好、先记账：窗口未开时页面加载完从记忆里读；已开时靠
    // 下面的 goto 推送切换。
    let target = if view.is_some() || tab.is_some() {
        let resolved = {
            let (memory_view, memory_tab) = match app.try_state::<Arc<AppState>>() {
                Some(state) => match state.settings_win.lock() {
                    Ok(memory) => (memory.view.clone(), memory.tab.clone()),
                    Err(_) => (String::new(), String::new()),
                },
                None => (String::new(), String::new()),
            };
            resolve_main_target(view, tab, &memory_view, &memory_tab)
        };
        if let Some(state) = app.try_state::<Arc<AppState>>() {
            if let Ok(mut memory) = state.settings_win.lock() {
                memory.view = resolved.0.clone();
                memory.tab = resolved.1.clone();
            }
        }
        Some(resolved)
    } else {
        None
    };
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        if target.is_some() {
            // 页面按 get_settings_ui 读回记忆里的落点切换；页面脚本还没加载完
            // 时静默忽略，加载完读记忆同样能落到目标。
            let _ = window
                .eval("window.agentbellMainRefresh && window.agentbellMainRefresh(\"goto\");");
        }
        return;
    }
    open_settings(app);
}

/// 主界面数据变化时的刷新推送（E）：向设置窗口（主界面页面）eval 一条
/// window.agentbellMainRefresh('原因')。原因用简短英文标识（reminder/ack/
/// mute/history/privacy/goto）。窗口没开或页面脚本还没定义处理函数（刚建窗、
/// 仍在加载）时静默忽略——随后的下一次变化会再推，不会永久丢。
/// 状态侧入口：拿不到应用句柄（单元测试、启动极早期）时整段跳过。
pub fn main_refresh(state: &AppState, reason: &str) {
    let Some(app) = state.app.get() else {
        return;
    };
    let Some(window) = app.get_webview_window("settings") else {
        return;
    };
    let _ = window.eval(format!(
        "window.agentbellMainRefresh && window.agentbellMainRefresh(\"{reason}\");"
    ));
}

/// 新建的设置窗口按记忆摆回去：先恢复上次的大小位置，再按需最大化
/// （Windows 会记住最大化前的尺寸，取消最大化时回到的就是这里摆的尺寸）。
fn restore_settings_window(app: &AppHandle, window: &WebviewWindow) {
    let Some(state) = app.try_state::<Arc<AppState>>() else {
        return;
    };
    let Ok(memory) = state.settings_win.lock() else {
        return;
    };
    let (rect, maximized) = (memory.rect, memory.maximized);
    drop(memory);
    if let Some(saved) = rect {
        let monitors: Vec<(i32, i32, u32, u32)> = window
            .available_monitors()
            .map(|list| {
                list.iter()
                    .map(|m| {
                        let work = m.work_area();
                        (
                            work.position.x,
                            work.position.y,
                            work.size.width,
                            work.size.height,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        if let Some((x, y, w, h)) = restore_settings_rect(saved, &monitors) {
            // 先定位到目标显示器再设尺寸，避免跨 DPI 显示器触发缩放畸变。
            let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
            let _ = window.set_size(tauri::PhysicalSize::new(w, h));
        }
    }
    if maximized {
        let _ = window.maximize();
    }
}

/// 设置窗口关闭前记下它的样子，下次打开照原样恢复。最大化或最小化时窗口矩形
/// 是铺满/收起后的，不能当还原尺寸记——这种情况只记「上次最大化」，矩形沿用
/// 更早的记录。
pub fn remember_settings_window(window: &tauri::Window) {
    let maximized = window.is_maximized().unwrap_or(false);
    let rect = if maximized || window.is_minimized().unwrap_or(false) {
        None
    } else {
        match (window.outer_position(), window.outer_size()) {
            (Ok(pos), Ok(size)) if size.width > 0 && size.height > 0 => {
                Some((pos.x, pos.y, size.width, size.height))
            }
            _ => None,
        }
    };
    let Some(state) = window.try_state::<Arc<AppState>>() else {
        return;
    };
    let Ok(mut memory) = state.settings_win.lock() else {
        return;
    };
    if rect.is_some() {
        memory.rect = rect;
    }
    memory.maximized = maximized;
}

/// 打开待处理列表视图；没有待处理时收起窗口。
pub fn show_pending_list(state: &AppState) {
    // 防窥模式（第 3 波）：列表行同样只展示助手名、类型与标题，正文与项目名
    // 隐藏——列表与卡片同屏展示，只脱一半防不住旁人。清单里的原始数据不动，
    // 行内确认与点击行查看（id 定位）都走原始数据。第 2 波：列表行展示数据
    // 按当前语言现场翻译（事件标签、占位助手名与占位项目名）。
    let lang = state.effective_language();
    let hide = crate::state::lock_or_recover(&state.settings).privacy_hide_details;
    let items: Vec<Reminder> = state
        .pending_items()
        .iter()
        .map(|reminder| localized_display(&privacy_display_copy(reminder, hide), lang))
        .collect();
    // 切到列表视图：卡片按钮不可见，二次确认态一并复位（本次任务 2）。
    state.reset_ack_arm();
    let Some(app) = state.app.get() else {
        return;
    };
    let Some(window) = app.get_webview_window("card") else {
        return;
    };
    if items.is_empty() {
        hide_card(state);
        return;
    }
    // 弹窗密度档（第 3 波）同理补推，堵启动丢档窗口。
    push_current_density(state, &window);
    // 界面语言（第 2 波）同理补推：页面按它切整组文案。
    push_current_lang(state, &window);
    let payload = serde_json::to_string(&items).unwrap_or_else(|_| "[]".into());
    let _ = window.eval(format!(
        "window.agentbellShowList && window.agentbellShowList({payload});"
    ));
    // 列表高度由前端按内容量好后回调 resize_card 调整，这里只负责显示。
    let _ = window.show();
    let _ = window.set_always_on_top(true);
    *state.card_view.lock_safe() = CardView::List;
}

/// 打开历史提醒回看视图（4.6 第一步）：复用卡片窗口展示留底的历史条目
/// （最新的在前，没有留底时前端给一句空态说明）。每条保留点击回到对应对话
/// 的落点跳转能力（handoff），跳转由 open_history_entry 命令执行。
/// 第 2 波：旧留底里的事件标签、占位助手名与占位项目名按当前语言现场翻译；
/// 真实对话标题、真实项目目录名与外部原文绝不机翻。
pub fn show_history(state: &AppState) {
    let lang = state.effective_language();
    let items: Vec<Reminder> = state
        .history_entries()
        .iter()
        .map(|reminder| localized_display(reminder, lang))
        .collect();
    // 切到历史回看视图：卡片按钮不可见，二次确认态一并复位（本次任务 2）。
    state.reset_ack_arm();
    let Some(app) = state.app.get() else {
        return;
    };
    let Some(window) = app.get_webview_window("card") else {
        return;
    };
    // 历史回看不受防窥模式影响（第 3 波）：留底完整保留，事后回看也要看全；
    // 防窥只管弹窗时刻的旁人偷看。弹窗密度档照常补推。
    push_current_density(state, &window);
    // 界面语言（第 2 波）同理补推。
    push_current_lang(state, &window);
    let payload = serde_json::to_string(&items).unwrap_or_else(|_| "[]".into());
    let _ = window.eval(format!(
        "window.agentbellShowHistory && window.agentbellShowHistory({payload});"
    ));
    let _ = window.show();
    let _ = window.set_always_on_top(true);
    *state.card_view.lock_safe() = CardView::History;
}

pub fn hide_card(state: &AppState) {
    let Some(app) = state.app.get() else {
        return;
    };
    let Some(window) = app.get_webview_window("card") else {
        return;
    };
    *state.card_view.lock_safe() = CardView::Hidden;
    #[cfg(windows)]
    {
        if let Some(hwnd) = hwnd_of(&window) {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window.hide();
    }
}

// ---------------- Windows 系统通知（4.3） ----------------

/// 发一条 Windows 系统通知（右下角滑出的系统样式通知条，自动留在通知中心）：
/// 标题＝助手名＋事件，正文＝对话标题与补充说明。第一版按不带按钮的简单通知
/// 做（点击通知不做动作，属进阶）；无界面句柄（单元测试、启动极早期）时
/// 静默跳过——通知只是展示形式，提醒已照常入账。
/// 防窥模式（第 3 波）开着时正文不再拼补充说明，只留对话标题——系统通知
/// 同样可能被旁人看到，防窥要防到底。
pub fn send_system_notification(state: &AppState, reminder: &Reminder) {
    let Some(app) = state.app.get() else {
        return;
    };
    // 第 2 波：标题（助手名 + 事件标签）与占位项目按当前语言现场翻译；
    // 正文里的外部原文（对话标题、说明）绝不机翻。
    let lang = state.effective_language();
    let shown_reminder = localized_display(reminder, lang);
    let hide = crate::state::lock_or_recover(&state.settings).privacy_hide_details;
    let mut body = shown_reminder.title.clone();
    if !hide {
        let message = shown_reminder.message.trim();
        if !message.is_empty() {
            body.push('\n');
            body.push_str(message);
        }
    }
    let shown = app
        .notification()
        .builder()
        .title(format!(
            "{} {}",
            shown_reminder.agent_name, shown_reminder.event_label
        ))
        .body(body)
        .show();
    match shown {
        Ok(()) => crate::pipe::log(&format!("notify system ok id={}", reminder.id)),
        Err(err) => crate::pipe::log(&format!(
            "notify system failed id={} err={err}",
            reminder.id
        )),
    }
}

// ---------------- 全屏聚焦遮罩（4.7） ----------------

/// 遮罩窗口：透明置顶、不进任务栏、不抢键盘焦点（点按钮靠鼠标，与产品
/// 「置顶但不抢焦点」原则一致）；随启动创建并隐藏待命，与边缘光晕/悬浮胶囊
/// 同一做法。窗口标题按当前生效语言（第 2 波三语），切语言时随联动刷新。
pub fn create_mask_window(app: &AppHandle, state: &AppState) -> tauri::Result<()> {
    let title = agentbell_core::i18n::t(
        agentbell_core::i18n::Key::MaskWindowTitle,
        state.effective_language(),
    );
    WebviewWindowBuilder::new(app, "mask", WebviewUrl::App("mask.html".into()))
        .title(title)
        .inner_size(800.0, 500.0)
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

/// 升级展示遮罩：把提醒交给遮罩页面（半透明暗幕＋中央放大确认卡），再把
/// 窗口盖满主屏工作区——第一版只做主屏，与边缘光晕同一口径。
pub fn show_mask(state: &AppState, reminder: &Reminder) {
    let Some(app) = state.app.get() else {
        return;
    };
    let Some(window) = app.get_webview_window("mask") else {
        crate::pipe::log("show_mask: mask window missing");
        return;
    };
    // 展示前同步一次主题档：启动那一刻的推送可能落在页面脚本加载完成之前。
    push_current_theme(state, &window);
    // 减弱动态档（第 7 波）同理补推：遮罩直接显现不做淡入缩放。
    push_current_reduce_motion(state, &window);
    // 界面语言（第 2 波）同理补推。
    push_current_lang(state, &window);
    // 防窥模式（第 3 波）：全屏确认卡同样只留助手名、类型与标题，
    // 正文详情与项目名隐藏——遮罩盖满整屏，旁边看得更清楚。
    // 第 2 波：展示数据按当前语言现场翻译后发页面。
    let shown = localized_for_window(state, reminder);
    let payload = serde_json::to_string(&shown).unwrap_or_else(|_| "null".into());
    let _ = window.eval(format!(
        "window.agentbellMask && window.agentbellMask({payload});"
    ));
    anchor_fullscreen_primary(&window);
}

/// 收起遮罩：窗口藏回待命，页面状态一并复位（下次展示重新播进场动画）。
pub fn hide_mask(state: &AppState) {
    let Some(app) = state.app.get() else {
        return;
    };
    if let Some(window) = app.get_webview_window("mask") {
        let _ = window.eval("window.agentbellMask && window.agentbellMask(null);");
        let _ = window.hide();
    }
}

#[cfg(windows)]
fn hwnd_of(window: &WebviewWindow) -> Option<windows::Win32::Foundation::HWND> {
    let raw = window.hwnd().ok()?;
    Some(windows::Win32::Foundation::HWND(raw.0))
}

// ---------------- 提醒界面主题（形态细节 3） ----------------

/// 「提醒界面主题」档位 → 页面脚本里的模式名（纯逻辑换算，测试覆盖）。
/// 跟随系统传 system：页面不干预配色，交给界面框架读系统深浅的现成能力。
fn ui_theme_mode(theme: UiTheme) -> &'static str {
    match theme {
        UiTheme::FollowSystem => "system",
        UiTheme::Dark => "dark",
        UiTheme::Light => "light",
    }
}

/// 把当前设置的主题档推给四块自绘界面（卡片/细横条、遮罩、悬浮胶囊、主界面）：
/// 「跟随系统」传 system，页面交给界面框架读系统深浅的现成能力（CSS 的
/// color-scheme 与 light-dark() 双值变量）；框架读不了系统深浅时页面自行
/// 降级为固定深色。光晕是级别色光带，不受主题影响，不在推送范围。
/// 网页窗口随启动创建并常驻，隐藏时同样收得到推送——换档即时生效，无需重启。
/// 主界面（产品决定 6）：设置里换主题档时主界面和小卡片一起换色。
pub fn apply_ui_theme(state: &AppState) {
    let Some(app) = state.app.get() else {
        return;
    };
    let mode = ui_theme_mode(state.settings.lock_safe().ui_theme);
    for name in ["card", "mask", "capsule", "settings"] {
        if let Some(window) = app.get_webview_window(name) {
            push_theme_once(&window, mode);
        }
    }
}

/// 把主题档推给单个网页窗口：页面脚本还没定义 agentbellTheme（刚启动、页面
/// 仍在加载）时静默跳过，后续展示与设置变更会再推，不会永久丢档。
fn push_theme_once(window: &WebviewWindow, mode: &str) {
    let _ = window.eval(format!(
        "window.agentbellTheme && window.agentbellTheme(\"{mode}\");"
    ));
}

/// 按当前设置把主题档推给一扇窗口：各展示路径在弹出前各补一次，堵住
/// 「启动推送早于页面脚本加载完成」的丢档窗口。
pub fn push_current_theme(state: &AppState, window: &WebviewWindow) {
    let mode = ui_theme_mode(state.settings.lock_safe().ui_theme);
    push_theme_once(window, mode);
}

// ---------------- 减弱弹窗与光晕动态效果（第 7 波 reduce-motion） ----------------

/// 把当前设置的「减弱动态效果」推给卡片、遮罩与光晕三个自绘页面：页面给
/// html 挂上 reduce-motion 类后取消弹跳入场、脉冲光圈、细横条滑动、光晕
/// 呼吸与遮罩淡入缩放。网页窗口随启动创建并常驻，隐藏时同样收得到推送——
/// 换档即时生效，无需重启；页面脚本还没定义处理函数（刚启动、仍在加载）
/// 时静默跳过，随后的展示与光晕点亮路径会再补推，不会永久丢档。
pub fn apply_reduce_motion(state: &AppState) {
    let Some(app) = state.app.get() else {
        return;
    };
    let on = state.settings.lock_safe().reduce_motion;
    for name in ["card", "mask", "glow"] {
        if let Some(window) = app.get_webview_window(name) {
            push_reduce_motion_once(&window, on);
        }
    }
}

/// 把减弱动态档推给单个网页窗口（页面侧 agentbellReduceMotion）。
fn push_reduce_motion_once(window: &WebviewWindow, on: bool) {
    let _ = window.eval(format!(
        "window.agentbellReduceMotion && window.agentbellReduceMotion({on});"
    ));
}

/// 按当前设置把减弱动态档推给一扇窗口：各展示路径与光晕点亮在推送前各补
/// 一次，堵住「启动推送早于页面脚本加载完成」的丢档窗口。
pub fn push_current_reduce_motion(state: &AppState, window: &WebviewWindow) {
    let on = state.settings.lock_safe().reduce_motion;
    push_reduce_motion_once(window, on);
}

/// 把「知道了」的二次确认态推给卡片页面（本次任务 2）：armed=true 时按钮
/// 文字换成「再点一次确认」，false 时还原「知道了」（到点还原定时与重新
/// 展示时调用）。页面脚本还没定义处理函数（刚启动、仍在加载）时静默跳过
/// ——随后的展示推送会再对齐，不会永久丢档。
pub fn push_ack_arm(state: &AppState, armed: bool) {
    let Some(app) = state.app.get() else {
        return;
    };
    if let Some(window) = app.get_webview_window("card") {
        let _ = window.eval(format!(
            "window.agentbellAckArm && window.agentbellAckArm({armed});"
        ));
    }
}

// ---------------- 全屏感知与键鼠空闲查询（3.5 / 1.3-2） ----------------

/// 全屏判定纯逻辑（3.5）：窗口矩形与它所在显示器的完整矩形完全重合，
/// 才算「铺满了整块屏幕」。显示器矩形取不到（None，查询失败或特殊窗口）
/// 一律按非全屏处理——宁可不静音也不误静音。最大化窗口带着看不见的调整
/// 边框（四周多出约 8 像素），不会与显示器矩形重合，因此不算全屏。
pub fn is_fullscreen_rects(
    win: (i32, i32, i32, i32),
    monitor: Option<(i32, i32, i32, i32)>,
) -> bool {
    match monitor {
        Some(m) => win == m,
        None => false,
    }
}

/// 全屏静音的判定纯逻辑（3.5 + 本次任务 2）：全屏静音开着、且确实处于全屏、
/// 且（重要例外没开，或这条提醒是轻级别）时才把提示音与语音全部压住。
/// 「全屏时重要提醒照常响」开着时只压轻级别（已完成/普通通报），
/// 待确认与出错放行。重要级别的口径与免打扰/夜间轻声的时段例外
/// （state::important_bypass_passes）同一份判定。
pub fn fullscreen_suppresses(enabled: bool, fullscreen: bool, bypass: bool, level: u8) -> bool {
    enabled && fullscreen && !crate::state::important_bypass_passes(bypass, level)
}

/// 键鼠空闲纯逻辑（1.3-2）：距最后一次键鼠输入过了多少秒。
/// GetTickCount 的计数值约 49.7 天绕回一次，用回绕减法算差值，
/// 绕回后也不会算出天文数字。
pub fn input_idle_secs(last_input_tick: u32, now_tick: u32) -> u64 {
    u64::from(now_tick.wrapping_sub(last_input_tick)) / 1000
}

/// 当前最前面的窗口是否铺满了它所在的整块显示器（3.5）。提醒到达时查一次，
/// 不做后台常盯：取前台窗口矩形，与该窗口所在显示器的完整矩形比较。
/// 任何一步探不准（没有前台窗口、取不到窗口矩形、取不到显示器信息）
/// 都按非全屏返回 false——宁可不静音也不误静音；个别游戏或无边框全屏
/// 可能探不准，属于此列。
#[cfg(windows)]
pub fn fullscreen_window_detected() -> bool {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetDesktopWindow, GetForegroundWindow, GetShellWindow, GetWindowRect,
    };

    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() || hwnd == GetDesktopWindow() || hwnd == GetShellWindow() {
            return false;
        }
        // 排除 Windows 桌面与任务栏宿主窗口（点空桌面或按 Win+D 时其矩形恰好铺满整屏）。
        let mut class_buf = [0u16; 64];
        let class_len = GetClassNameW(hwnd, &mut class_buf);
        if class_len > 0 {
            let class_name = String::from_utf16_lossy(&class_buf[..class_len as usize]);
            if matches!(
                class_name.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                return false;
            }
        }
        let mut win_rect = RECT::default();
        if GetWindowRect(hwnd, &mut win_rect).is_err() {
            return false;
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return false;
        }
        let rect = |r: &RECT| (r.left, r.top, r.right, r.bottom);
        is_fullscreen_rects(rect(&win_rect), Some(rect(&info.rcMonitor)))
    }
}

#[cfg(not(windows))]
pub fn fullscreen_window_detected() -> bool {
    false
}

/// 距最后一次键鼠输入过去了多少秒；探不准（接口查询失败）返回 None，
/// 上层按「不知道」处理——照常发声，不误静音。
#[cfg(windows)]
pub fn input_idle_secs_now() -> Option<u64> {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
        return None;
    }
    Some(input_idle_secs(info.dwTime, unsafe { GetTickCount() }))
}

#[cfg(not(windows))]
pub fn input_idle_secs_now() -> Option<u64> {
    None
}

// ---------------- 定位与显示 ----------------

/// 计算「本进程坐标空间 → 真实物理像素」下，把逻辑尺寸换算成应传给 SetWindowPos 的值。
/// 通过对比显示器信息的坐标宽度与真实物理像素宽度自动探测：
/// - 进程按物理坐标工作（per-monitor aware）：比例 = 显示器缩放比
/// - 进程坐标被虚拟化放大：比例 = 缩放比 × 虚拟化系数
///
/// 两种情况都能得到正确的 SetWindowPos 尺寸。
#[cfg(windows)]
unsafe fn win32_scale_for(hmon: windows::Win32::Graphics::Gdi::HMONITOR) -> f64 {
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::{
        EnumDisplaySettingsW, GetMonitorInfoW, DEVMODEW, ENUM_CURRENT_SETTINGS, MONITORINFO,
        MONITORINFOEXW,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if !GetMonitorInfoW(hmon, &mut info as *mut _ as *mut MONITORINFO).as_bool() {
        return 1.0;
    }
    let mut dm = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    let mut dpi: u32 = 0;
    let mut dpi_y: u32 = 0;
    let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
    let s = if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 };
    if EnumDisplaySettingsW(
        PCWSTR::from_raw(info.szDevice.as_ptr()),
        ENUM_CURRENT_SETTINGS,
        &mut dm,
    )
    .as_bool()
        && dm.dmPelsWidth > 0
    {
        let gui_w = (info.monitorInfo.rcMonitor.right - info.monitorInfo.rcMonitor.left) as f64;
        let phys_w = dm.dmPelsWidth as f64;
        if gui_w > 0.0 {
            return s * (gui_w / phys_w);
        }
    }
    s
}

/// Windows：Win32 精确控制「置顶显示但不抢焦点」，支持指定逻辑尺寸（单卡/列表）。
/// 弹出位置取自用户设置（pos），默认仍是右下角；落点屏幕取自设置（screen，2.3）：
/// 默认跟随鼠标所在的那块屏，也可固定在主屏。常驻指示器（悬浮胶囊）也复用这里。
#[cfg(windows)]
pub fn anchor_and_show(
    window: &WebviewWindow,
    logical_w: f64,
    logical_h: f64,
    pos: Position,
    screen: CardScreen,
) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    };

    let Some(hwnd) = hwnd_of(window) else {
        crate::pipe::log("anchor_and_show: no hwnd");
        return;
    };
    unsafe {
        // 主屏在 Windows 桌面坐标系里左上角恒为 (0,0)，拿这个点去取显示器、
        // 配上「取不到就回落主屏」的标志，能稳定命中主屏；跟随鼠标则先取光标位置。
        let mut point = POINT::default();
        if screen == CardScreen::FollowMouse
            && windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point).is_err()
        {
            // UAC/锁屏/远程桌面切换瞬间 GetCursorPos 可能失败，退回主屏而非丢弃提醒。
            crate::pipe::log("anchor_and_show: GetCursorPos failed, falling back to primary");
            point = POINT::default();
        }
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            crate::pipe::log("anchor_and_show: GetMonitorInfoW failed");
            return;
        }

        let scale = win32_scale_for(monitor);
        let width = (logical_w * scale) as i32;
        let height = (logical_h * scale) as i32;
        let margin = (16.0 * scale) as i32;
        let work = info.rcWork;
        let (x, y) = pos.place(
            work.left,
            work.top,
            work.right - work.left,
            work.bottom - work.top,
            width,
            height,
            margin,
        );

        let placed = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        if let Err(err) = placed {
            crate::pipe::log(&format!(
                "anchor_and_show: SetWindowPos failed at {x},{y} {width}x{height} err={err:?}"
            ));
        } else {
            crate::pipe::log(&format!(
                "anchor_and_show: ok at {x},{y} {width}x{height} scale={scale:.2} screen={screen:?} cursor={}",
                point.x
            ));
        }
    }
}

/// macOS / Linux：用 Tauri 的窗口 API 定位到设置选定的屏幕（跟随鼠标或主屏）。
/// 注意：此分支未在真机上验证，行为差异（是否抢焦点）见 docs/zh-CN/cross-platform.md。
#[cfg(not(windows))]
pub fn anchor_and_show(
    window: &WebviewWindow,
    logical_w: f64,
    logical_h: f64,
    pos: Position,
    screen: CardScreen,
) {
    use tauri::PhysicalPosition;

    let app = window.app_handle().clone();
    let monitor = match screen {
        CardScreen::Primary => app.primary_monitor().ok().flatten(),
        CardScreen::FollowMouse => {
            let Ok(cursor) = app.cursor_position() else {
                return;
            };
            app.monitor_from_point(cursor).ok()
        }
    };
    let Some(monitor) = monitor else {
        return;
    };

    let scale = monitor.scale_factor();
    let width = (logical_w * scale) as i32;
    let height = (logical_h * scale) as i32;
    let margin = (16.0 * scale) as i32;
    let work = monitor.work_area();
    let (x, y) = pos.place(
        work.position.x,
        work.position.y,
        work.size.width as i32,
        work.size.height as i32,
        width,
        height,
        margin,
    );

    let _ = window.set_always_on_top(true);
    let _ = window.set_position(PhysicalPosition::new(x, y));
    let _ = window.set_size(tauri::PhysicalSize::new(width, height));
    let _ = window.show();
}

/// 把窗口盖满主屏的工作区（去掉任务栏后的可用区域），置顶且不抢焦点。
/// 边缘光晕（4.2）专用：光带贴工作区四边，天然避开任务栏，不与它抢视觉。
/// 第一版只做主屏；多屏扩展留待后续（每块屏各盖一个同款窗口即可）。
/// 坐标直接用显示器信息的物理像素，无需按缩放比换算——盖满整块区域与缩放无关。
#[cfg(windows)]
pub fn anchor_fullscreen_primary(window: &WebviewWindow) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    };

    let Some(hwnd) = hwnd_of(window) else {
        crate::pipe::log("anchor_fullscreen_primary: no hwnd");
        return;
    };
    unsafe {
        // 主屏在 Windows 桌面坐标系里左上角恒为 (0,0)，拿这个点取主显示器，
        // 取不到时回落标志也是主屏，两路都稳定命中。
        let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            crate::pipe::log("anchor_fullscreen_primary: GetMonitorInfoW failed");
            return;
        }
        let work = info.rcWork;
        let placed = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            work.left,
            work.top,
            work.right - work.left,
            work.bottom - work.top,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        if placed.is_err() {
            crate::pipe::log("anchor_fullscreen_primary: SetWindowPos failed");
        }
    }
}

/// macOS / Linux：盖满主屏工作区（同上，Tauri 版写法）。未在真机验证。
#[cfg(not(windows))]
pub fn anchor_fullscreen_primary(window: &WebviewWindow) {
    use tauri::PhysicalPosition;
    let app = window.app_handle().clone();
    let Some(monitor) = app.primary_monitor().ok().flatten() else {
        return;
    };
    let work = monitor.work_area();
    let _ = window.set_always_on_top(true);
    let _ = window.set_position(PhysicalPosition::new(work.position.x, work.position.y));
    let _ = window.set_size(tauri::PhysicalSize::new(work.size.width, work.size.height));
    let _ = window.show();
}

/// 前端量好内容高度后回调：调整窗口尺寸并按设置位置重新锚定。
/// 弹窗密度档（第 3 波）决定窗口宽度与高度上限——大字档字号大，同一内容
/// 占高更多，上限相应放宽避免正文被裁；标准档与改动前写死的 380×460 一致。
#[tauri::command]
pub fn resize_card(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    height: f64,
) -> Result<(), String> {
    require_window_label(&window, "card")?;
    if !height.is_finite() {
        return Ok(());
    }
    let (width, max_h) = {
        let s = crate::state::lock_or_recover(&state.settings);
        let (width, _) = s.card_density.card_size();
        (width, s.card_density.card_max_height())
    };
    let h = height.clamp(120.0, max_h);
    anchor_card_in_place(state.inner().as_ref(), &window, width, h);
    Ok(())
}

/// 卡片内容高度重算时按卡片当前所在显示器锚定，避免鼠标晃动到副屏导致卡片跳屏/缩放畸变。
#[cfg(windows)]
fn anchor_card_in_place(state: &AppState, window: &WebviewWindow, logical_w: f64, logical_h: f64) {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    };
    let pos = crate::state::lock_or_recover(&state.settings).position;
    *crate::state::lock_or_recover(&state.card_size) = (logical_w, logical_h);
    let Some(hwnd) = hwnd_of(window) else {
        return;
    };
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            anchor_card(state, window, logical_w, logical_h, CardKind::Card);
            return;
        }
        let scale = win32_scale_for(monitor);
        let width = (logical_w * scale) as i32;
        let height = (logical_h * scale) as i32;
        let margin = (16.0 * scale) as i32;
        let work = info.rcWork;
        let (x, y) = pos.place(
            work.left,
            work.top,
            work.right - work.left,
            work.bottom - work.top,
            width,
            height,
            margin,
        );
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

#[cfg(not(windows))]
fn anchor_card_in_place(state: &AppState, window: &WebviewWindow, logical_w: f64, logical_h: f64) {
    anchor_card(state, window, logical_w, logical_h, CardKind::Card);
}

/// 列表行内撤销单条提醒。
#[tauri::command]
pub fn ack_one(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    id: String,
) -> Result<(), String> {
    require_window_label(&window, "card")?;
    state.dismiss(&id, "ui:ack_one");
    Ok(())
}

#[tauri::command]
pub fn snooze_card(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    id: Option<String>,
    minutes: Option<u64>,
) -> Result<bool, String> {
    require_window_label(&window, "card")?;
    Ok(state
        .snooze_reminder(id.as_deref(), minutes.unwrap_or(5))
        .is_some())
}

/// 仅收起当前视图（不确认任何提醒）。
#[tauri::command]
pub fn dismiss_view(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<(), String> {
    require_window_label(&window, "card")?;
    crate::pipe::log("dismiss_view");
    hide_card(state.inner().as_ref());
    Ok(())
}

#[tauri::command]
pub fn ack(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<(), String> {
    require_window_label(&window, "card")?;
    state.ack_all("ui:ack");
    Ok(())
}

/// 卡片上的「知道了」（本次任务 2）：交由状态侧按「确认需二次点击」开关
/// 裁决——关着一次点击即确认（现状行为），开着按二次确认窗口判定，窗口内
/// 第二次点击才确认。待处理列表的「全部确认」与行内「×」仍走 ack/ack_one，
/// 不在此列。键盘的回车/ Esc 确认同样维持一次按键即确认。
#[tauri::command]
pub fn ack_click(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    id: Option<String>,
) -> Result<(), String> {
    require_window_label(&window, "card")?;
    state.ack_click_for_id(id.as_deref());
    Ok(())
}

/// 卡片标题与正文区域的点击（本次任务 1）：按设置的「点击卡片」档分流——
/// 打开对话（默认，与右下角跳转按钮同路）/ 打开项目 / 确认掉（与「知道了」
/// 一致）。两个按钮各走各的，不受影响。
#[tauri::command]
pub fn card_blank_click(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    id: Option<String>,
) -> Result<(), String> {
    require_window_label(&window, "card")?;
    card_blank_click_inner(state.inner().as_ref(), id);
    Ok(())
}

/// card_blank_click 的实质逻辑：按当前设置分流到三个动作，测试直接调它。
pub fn card_blank_click_inner(state: &AppState, id: Option<String>) {
    let action = state.settings.lock_safe().card_click_action;
    match action {
        // 跳转成败对卡片点击无感（成败都由被撤提醒与既有日志记录）。
        CardClickAction::Session => {
            open_session_inner(state, id, crate::state::UiSource::Card);
        }
        CardClickAction::Workspace => open_workspace_inner(state, id),
        // 「确认掉」与卡片「知道了」按钮同一套范围规则（第 1 波）：默认清空
        // 全部（现状），选「仅当前条」时只撤正在展示的这一条。
        CardClickAction::Ack => state.ack_from_card_for_id(id.as_deref(), "ui:card_click"),
    }
}

#[tauri::command]
pub fn dismiss(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<(), String> {
    require_window_label(&window, "card")?;
    state.ack_all("ui:dismiss");
    Ok(())
}

/// 卡片上的「打开对话 / 打开项目」：按智能体能力调起对应程序。
///
/// 档位由 `agentbell_core::handoff` 决定，这里是执行侧：
/// 会话级深链打不开（协议未注册、版本不认）就退到项目目录，
/// 避免用户点了没反应还以为程序坏了。打开成功后撤销这一条提醒——人已经去处理了。
#[tauri::command]
pub fn open_session(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    id: Option<String>,
) -> Result<(), String> {
    require_window_label(&window, "card")?;
    open_session_inner(state.inner().as_ref(), id, crate::state::UiSource::Card);
    Ok(())
}

/// open_session 的实质逻辑：遮罩上的「打开对话」（4.7）、卡片按钮与主界面的
/// 跳回按钮共用同一套落点跳转，跳转成功提醒随之撤销。返回是否打开成功
/// （主界面侧要把成功或失败带回去给用户看）。来源决定撤销的方式：角落侧
/// 走旧路（卡片一并收起），主界面侧不碰角落卡片。
/// 返回值：false＝没找到这条提醒，或落点打不开（深链未注册、目录不存在等）。
pub fn open_session_inner(
    state: &AppState,
    id: Option<String>,
    source: crate::state::UiSource,
) -> bool {
    let current = state.current.lock_safe().clone();
    let pending = state.pending.lock_safe().clone();
    // 列表里点开的行必须按 id 定位：宿主侧的 current 只在实时事件时更新。
    // 指定了 id 却找不到就不动作，宁可没反应也不能跳错会话。
    let wanted = id.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let reminder = match wanted {
        Some(wanted) => current
            .filter(|r| r.id == wanted)
            .or_else(|| pending.into_iter().find(|r| r.id == wanted)),
        None => current,
    };
    let Some(reminder) = reminder else {
        return false;
    };
    if launch_handoff(state, &reminder, false) {
        state.dismiss_for(&reminder.id, "ui:open_session", source);
        return true;
    }
    false
}

/// 「打开项目」档（本次任务 1）：按纯逻辑计划执行——优先工作区/目录档的
/// 既有落点链（会话级深链剔除），DSH 这类没有项目概念的宿主直接开项目
/// 目录，目录也没有就退回「打开对话」的默认落点，至少点了有反应。
fn open_workspace_inner(state: &AppState, id: Option<String>) {
    let current = state.current.lock_safe().clone();
    let pending = state.pending.lock_safe().clone();
    // 与 open_session_inner 同一套按 id 定位：列表里点开的行宿主侧 current
    // 并不跟着变，指定了 id 却找不到就不动作。
    let wanted = id.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let reminder = match wanted {
        Some(wanted) => current
            .filter(|r| r.id == wanted)
            .or_else(|| pending.into_iter().find(|r| r.id == wanted)),
        None => current,
    };
    let Some(reminder) = reminder else {
        return;
    };
    match workspace_open_plan(&reminder.agent, &reminder.cwd) {
        WorkspaceOpen::HandoffChain => {
            if launch_handoff(state, &reminder, true) {
                state.dismiss(&reminder.id, "ui:card_click_workspace");
            }
        }
        WorkspaceOpen::Directory(dir) => {
            if open_external(&dir) {
                crate::pipe::log(&format!(
                    "handoff agent={} tier=directory mode=card_click_workspace",
                    reminder.agent
                ));
                state.dismiss(&reminder.id, "ui:card_click_workspace");
            }
        }
        WorkspaceOpen::SessionFallback => {
            open_session_inner(state, Some(reminder.id), crate::state::UiSource::Card);
        }
    }
}

/// 「打开项目」落点的打开方式（本次任务 1 的纯逻辑）：
/// - HandoffChain：走与跳转按钮同一套落点链，但会话级深链剔除
///   （ZCode/Trae 的工作区深链、目录档与终端窗口识别等既有规则全保留）；
/// - Directory：直接打开项目目录（DSH 这类只有应用档、没有项目概念的宿主，
///   有项目目录就开文件夹）；
/// - SessionFallback：没有项目可开（无工作区、无目录）时退回「打开对话」
///   的默认落点——点了没反应比退回更难排查。
#[derive(Debug, Clone, PartialEq, Eq)]
enum WorkspaceOpen {
    HandoffChain,
    Directory(String),
    SessionFallback,
}

fn workspace_open_plan(agent: &str, cwd: &str) -> WorkspaceOpen {
    // 清掉会话标识再解析：会话档深链随之消失，落点自然降到工作区/目录/应用档。
    let Some(target) = agentbell_core::handoff::resolve(agent, "", cwd) else {
        return WorkspaceOpen::SessionFallback;
    };
    match target.tier() {
        // 应用档（如 DSH）：有安全的本地项目目录就直接开文件夹，否则退回打开对话。
        "app" => {
            if agentbell_core::handoff::is_safe_local_dir_path(cwd) {
                WorkspaceOpen::Directory(cwd.trim().to_string())
            } else {
                WorkspaceOpen::SessionFallback
            }
        }
        // 工作区/目录档：走既有落点链。
        _ => WorkspaceOpen::HandoffChain,
    }
}

// ---------------- 遮罩上的按钮（4.7） ----------------

/// 遮罩上的「知道了」：确认这一条（移出待处理清单），遮罩随之收起。
#[tauri::command]
pub fn mask_ack(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    id: String,
) -> Result<(), String> {
    require_window_label(&window, "mask")?;
    crate::pipe::log(&format!("mask ack id={id}"));
    let inner = state.inner().as_ref();
    inner.mask_close_current();
    inner.dismiss(&id, "mask:ack");
    Ok(())
}

/// 遮罩上的「打开对话」：与卡片按钮同一套落点跳转（会话/项目/窗口/目录四档），
/// 跳转成功提醒随之撤销；无论成败都先收起遮罩——遮罩是最后通牒形态，
/// 点过按钮就算处理过这一次，提醒没撤掉时托盘列表里仍找得回。
#[tauri::command]
pub fn mask_open(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    id: String,
) -> Result<(), String> {
    require_window_label(&window, "mask")?;
    crate::pipe::log(&format!("mask open id={id}"));
    let inner = state.inner().as_ref();
    inner.mask_close_current();
    open_session_inner(inner, Some(id), crate::state::UiSource::Card);
    Ok(())
}

/// 点遮罩任意空白处退回：收起遮罩，这一条不再自动重试（提醒仍在待处理清单里）。
#[tauri::command]
pub fn mask_back(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<(), String> {
    require_window_label(&window, "mask")?;
    let backed = state.inner().as_ref().mask_back_out();
    crate::pipe::log(&format!(
        "mask back id={}",
        backed.as_deref().unwrap_or("-")
    ));
    Ok(())
}

#[tauri::command]
pub fn mask_snooze(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    id: String,
    minutes: Option<u64>,
) -> Result<bool, String> {
    require_window_label(&window, "mask")?;
    crate::pipe::log(&format!("mask snooze id={id}"));
    let inner = state.inner().as_ref();
    inner.mask_close_current();
    Ok(inner
        .snooze_reminder(Some(&id), minutes.unwrap_or(5))
        .is_some())
}

/// 历史条目的点击回跳（4.6 第一步）：按 id 从本机历史留底里找出那条记录，
/// 走与卡片点击完全相同的落点逻辑（handoff 四档 + 各家直达路径）。
/// 历史条目不在待处理清单里，没有撤销动作；打开成功后收起回看视图——
/// 人已经被带去处理了，视图还挂在屏幕上反而碍事。
#[tauri::command]
pub fn open_history_entry(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Arc<AppState>>,
    id: String,
) -> Result<(), String> {
    require_window_label(&window, "card")?;
    open_history_entry_inner(state.inner().as_ref(), &id, crate::state::UiSource::Card);
    Ok(())
}

/// 历史条目点击回跳的实质逻辑（三区工作台）：按 id 从本机历史留底里找出那条
/// 记录，走与卡片点击完全相同的落点逻辑。返回是否打开成功（主界面侧要把
/// 成功或失败带回去给用户看）。来源决定收尾方式：角落侧走旧路（回看视图
/// 随之收起），主界面侧不碰角落卡片。
/// 返回值：false＝历史里找不到这条，或落点打不开。
pub fn open_history_entry_inner(
    state: &AppState,
    id: &str,
    source: crate::state::UiSource,
) -> bool {
    let Some(reminder) = state.history_find(id) else {
        crate::pipe::log(&format!("history open miss id={id}"));
        return false;
    };
    if launch_handoff(state, &reminder, false) {
        crate::pipe::log(&format!("history open ok id={id} agent={}", reminder.agent));
        // 只有角落侧的回跳才收起旧回看视图；主界面侧的回跳不碰角落卡片
        // （产品决定 3：角落只负责弹单条新提醒）。
        if source == crate::state::UiSource::Card {
            hide_card(state);
        }
        return true;
    }
    false
}

/// 解析并执行一条提醒的落点打开（会话 / 项目 / 窗口 / 目录四档 + 各家直达路径），
/// 返回是否打开成功。撤销提醒与收起视图由调用方决定。
///
/// `skip_session_tier`（本次任务 1「打开项目」档）：会话级深链不参与——
/// 会话档按清掉会话标识的口径重新解析，自然降到工作区/目录档；本来就是
/// 工作区以下档的维持原样。会话标识本身保持完整，终端窗口识别的记忆键
/// （`agent|session_id`）不受影响。
///
/// ZCode 例外：深链打开项目时宿主可能弹「打开外部链接工作区？」确认框，
/// 先试它官方的 `--open-workspace` 开关直达（见 `zcode_program_launch`），
/// 失败再落回深链，最后才是目录兜底。
/// Trae 同理：深链只能聚焦应用，优先直接启动本体并传项目目录
/// （见 `trae_program_launch`），深链作后备。
///
/// 自动识别终端窗口（1.3 组 1 第 4 条）是「打开窗口」档的默认增强：在终端里
/// 跑的助手（落点只能到目录档，或更深一档没打开时）先自动找终端窗口切过去，
/// 设置里关掉或找不到候选再按现有规则往下走（见 `focus_terminal_window`）。
fn launch_handoff(state: &AppState, reminder: &Reminder, skip_session_tier: bool) -> bool {
    let Some(mut target) =
        agentbell_core::handoff::resolve(&reminder.agent, &reminder.session_id, &reminder.cwd)
    else {
        return false;
    };
    if skip_session_tier {
        if let agentbell_core::handoff::Handoff::Session(_) = target {
            match agentbell_core::handoff::resolve(&reminder.agent, "", &reminder.cwd) {
                Some(downgraded) => target = downgraded,
                None => return false,
            }
        }
    }

    let agent_lower = reminder.agent.trim().to_ascii_lowercase();
    // Trae CN 没有「按本地会话 ID 打开对话」的路由，Agent 窗口本身也没有工作区：
    // 把目录交给 `--reuse-window` 无法复用它，只会另开一个 IDE 窗口（实测）。
    // 因此优先把已在运行的 Trae 窗口带到前台；没在运行才以项目目录启动。
    if agent_lower == "trae" {
        if focus_trae_window(&reminder.cwd) {
            crate::pipe::log("handoff agent=trae tier=workspace mode=focus ok");
            return true;
        }
        if let Some((program, args)) = trae_program_launch(&reminder.cwd) {
            if open_program_args(&program, &args) {
                crate::pipe::log("handoff agent=trae tier=workspace mode=program ok");
                return true;
            }
        }
        crate::pipe::log("handoff agent=trae mode=program miss, falling back to deep link");
    }

    // ZCode 的深链打开项目时宿主可能弹「打开外部链接工作区？」确认框；
    // 它官方的开目录开关（资源管理器右键「在ZCode中打开」同款）直达不弹框。
    // 系统登记处定位不到 ZCode 本体或启动失败时，自然落回下面的深链分支。
    if agent_lower == "zcode" {
        if let Some((program, args)) = zcode_program_launch(&reminder.cwd) {
            if open_program_args(&program, &args) {
                crate::pipe::log("handoff agent=zcode tier=workspace mode=program ok");
                return true;
            }
        }
        crate::pipe::log("handoff agent=zcode mode=program miss, falling back to deep link");
    }

    // DSH：官方深链只负责「把窗口带到前台」，而 Windows 的前台锁定会吞掉跨进程
    // SetForegroundWindow（实测 SetForegroundWindow 直接返回 false）。所以先自己把
    // 已有窗口抬起来并确认确实成了前台；没有窗口或抬不起来才走深链（还兼冷启动）。
    if agent_lower == "dsh" {
        if focus_dsh_window() {
            crate::pipe::log("handoff agent=dsh tier=app mode=focus ok");
            return true;
        }
        crate::pipe::log("handoff agent=dsh mode=focus miss, falling back to deep link");
    }

    // 按助手回跳方式（第 7 波 agent-handoff-preference）：同时具备桌面端与
    // 命令行版的助手（如 Codex，深链只会拉起桌面端）被用户放进「优先切回
    // 终端窗口」清单后，点击卡片先切回发起会话的终端窗口，找不到候选再走
    // 桌面端深链等默认落点。默认清单为空＝全部「自动」，此处完全不参与，
    // 与改动前的行为逐字一致。仍受「自动识别终端窗口」总开关与助手白名单
    // 约束：识别关着、或助手跑在自家图形窗口里时同样不切。
    let terminal_first = {
        let s = state.settings.lock_safe();
        s.auto_detect_terminal
            && agentbell_core::termwin::agent_runs_in_terminal(&reminder.agent)
            && agentbell_core::termwin::agent_is_terminal_first(
                &reminder.agent,
                &s.terminal_first_agents,
            )
            && !reminder.cwd.trim().is_empty()
    };
    if terminal_first && focus_terminal_window(state, reminder) {
        crate::pipe::log(&format!(
            "handoff agent={} mode=terminal_first ok",
            reminder.agent
        ));
        return true;
    }

    // 自动识别只对「会话可能跑在终端里」的助手生效；设置关掉即整体不参与，
    // 回到窗口档只认各家专属配置的现状。
    let auto_terminal = state.settings.lock_safe().auto_detect_terminal
        && agentbell_core::termwin::agent_runs_in_terminal(&reminder.agent)
        && !reminder.cwd.trim().is_empty();

    // 落点只有目录档（在终端里跑的助手）：先自动找终端窗口切过去，找不到再开目录。
    if target.tier() == "directory" && auto_terminal && focus_terminal_window(state, reminder) {
        return true;
    }

    if open_external(target.target()) {
        crate::pipe::log(&format!(
            "handoff agent={} tier={} ok",
            reminder.agent,
            target.tier()
        ));
        return true;
    }

    // 更高一级的落点没打开（深链未注册、版本不认等）：往下一档之前先试终端窗口。
    if target.tier() != "directory" && auto_terminal && focus_terminal_window(state, reminder) {
        crate::pipe::log(&format!(
            "handoff agent={} tier={} fell_back=window",
            reminder.agent,
            target.tier()
        ));
        return true;
    }

    if target.tier() != "directory" && !reminder.cwd.is_empty() && open_external(&reminder.cwd) {
        crate::pipe::log(&format!(
            "handoff agent={} tier={} fell_back=directory",
            reminder.agent,
            target.tier()
        ));
        return true;
    }

    crate::pipe::log(&format!(
        "handoff agent={} tier={} failed target={}",
        reminder.agent,
        target.tier(),
        target.target()
    ));
    false
}

fn is_allowed_handoff_uri(target: &str) -> bool {
    let lower = target.trim().to_ascii_lowercase();
    [
        "workbuddy://",
        "codex://",
        "qoder-cn://",
        "dsh://",
        "trae-cn://",
        "trae://",
        "zcode://",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
}

/// 交给操作系统打开白名单 URL 协议或已存在的本机目录，绝不直接执行任意命令、脚本或 UNC 路径。
#[cfg(windows)]
fn open_external(target: &str) -> bool {
    let target = target.trim();
    if target.is_empty() || target.chars().any(|c| c.is_control()) {
        return false;
    }
    if is_allowed_handoff_uri(target) {
        use windows::core::HSTRING;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let operation = HSTRING::from("open");
        let file = HSTRING::from(target);
        // ShellExecuteW 返回 HINSTANCE：大于 32 才是成功，小于等于 32 是错误码。
        let result = unsafe { ShellExecuteW(None, &operation, &file, None, None, SW_SHOWNORMAL) };
        return result.0 as isize > 32;
    }
    if agentbell_core::handoff::is_safe_local_dir_path(target)
        && std::path::Path::new(target).is_dir()
    {
        return std::process::Command::new("explorer.exe")
            .arg(target)
            .spawn()
            .is_ok();
    }
    crate::pipe::log(&format!("blocked unsafe open_external target={target}"));
    false
}

/// 交给操作系统打开路径的公开入口（本次任务 3）：设置页「打开数据文件夹」
/// 复用与跳转落点同一套系统打开逻辑（文件夹路径即调起文件管理器）。
pub fn open_external_public(target: &str) -> bool {
    open_external(target)
}

#[cfg(not(windows))]
fn open_external(target: &str) -> bool {
    let target = target.trim();
    if target.is_empty() || target.chars().any(|c| c.is_control()) {
        return false;
    }
    let allowed = is_allowed_handoff_uri(target)
        || (agentbell_core::handoff::is_safe_local_dir_path(target)
            && std::path::Path::new(target).is_dir());
    if !allowed {
        crate::pipe::log(&format!("blocked unsafe open_external target={target}"));
        return false;
    }
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut cmd = std::process::Command::new(opener);
    if is_allowed_handoff_uri(target) {
        cmd.arg(target);
    } else {
        cmd.arg("--").arg(target);
    }
    match cmd.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}

/// ZCode 工作区落点的「程序直达」目标：从系统登记处读出链接规则里的 ZCode
/// 本体路径，拼出 `--open-workspace` 参数列表。读不到或程序已不在时返回 None，
/// 调用方退回深链。
#[cfg(windows)]
fn zcode_program_launch(cwd: &str) -> Option<(String, Vec<String>)> {
    if !std::path::Path::new(cwd.trim()).is_dir() {
        return None;
    }
    let registered = registered_protocol_command("zcode")?;
    let (program, args) = agentbell_core::handoff::zcode_direct_launch_args(&registered, cwd)?;
    // 登记里的路径可能指向已被卸载或挪走的程序，确认还在再直启。
    std::path::Path::new(&program)
        .is_file()
        .then_some((program, args))
}

/// 枚举本机所有「可见且带标题」的顶层窗口，返回（句柄, 标题, 进程可执行文件
/// 路径小写）三元组。终端窗口自动识别（1.3 组 1 第 4 条）的候选来源；本进程
/// 自己的窗口（卡片、设置页等）跳过——它们永远不该成为「发起会话的终端」。
/// 枚举次序即屏幕叠放次序（最近动过的靠前），并列候选优先取靠前的一扇。
#[cfg(windows)]
fn enumerate_visible_windows() -> Vec<(windows::Win32::Foundation::HWND, String, String)> {
    use windows::core::{BOOL, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, TRUE};
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
        IsWindowVisible,
    };

    struct Ctx {
        found: Vec<(HWND, String, String)>,
    }

    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut Ctx);
        if !IsWindowVisible(hwnd).as_bool() {
            return TRUE;
        }
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return TRUE;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == std::process::id() {
            return TRUE;
        }
        let exe = match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(handle) => {
                let mut path = [0u16; 1024];
                let mut size = path.len() as u32;
                let ok = QueryFullProcessImageNameW(
                    handle,
                    PROCESS_NAME_WIN32,
                    PWSTR(path.as_mut_ptr()),
                    &mut size,
                )
                .is_ok();
                let _ = CloseHandle(handle);
                ok.then(|| String::from_utf16_lossy(&path[..size as usize]).to_lowercase())
            }
            Err(_) => None,
        };
        let Some(exe) = exe else {
            return TRUE;
        };
        let mut buf = vec![0u16; len as usize + 1];
        let copied = GetWindowTextW(hwnd, &mut buf);
        let title = String::from_utf16_lossy(&buf[..copied.max(0) as usize]);
        ctx.found.push((hwnd, title, exe));
        TRUE
    }

    let mut ctx = Ctx { found: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.found
}

fn exe_matches_name(exe_path: &str, exe_name: &str) -> bool {
    let exe = exe_path.trim().to_ascii_lowercase();
    let name = exe_name
        .trim()
        .trim_start_matches(['\\', '/'])
        .to_ascii_lowercase();
    if exe.is_empty() || name.is_empty() {
        return false;
    }
    match exe.strip_suffix(&name) {
        Some(prefix) => prefix.is_empty() || prefix.ends_with('\\') || prefix.ends_with('/'),
        None => false,
    }
}

/// 在可见窗口里按「可执行文件名边界」找宿主窗口，返回句柄与标题。
///
/// 各家的主窗口标题规则不同：IDE 系（Trae）标题里带项目目录名，桌面壳（DSH）
/// 就是产品名，所以匹配策略留给调用方。
#[cfg(windows)]
fn find_app_windows(exe_suffixes: &[&str]) -> Vec<(windows::Win32::Foundation::HWND, String)> {
    enumerate_visible_windows()
        .into_iter()
        .filter(|(_, _, exe)| {
            exe_suffixes
                .iter()
                .any(|suffix| exe_matches_name(exe, suffix))
        })
        .map(|(hwnd, title, _)| (hwnd, title))
        .collect()
}
/// 把窗口还原并抬到前台；返回它是否真的成了前台窗口。
///
/// Windows 的前台锁定会吞掉跨进程的 SetForegroundWindow，所以这里失败后补一次
/// SwitchToThisWindow（老的 Alt-Tab 通道），再确认一次结果——不做确认就会「点了
/// 没反应但提醒已经被撤掉」，比直接失败更难排查。
#[cfg(windows)]
fn raise_window(hwnd: windows::Win32::Foundation::HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, IsIconic, SetForegroundWindow, ShowWindow, SwitchToThisWindow,
        SW_RESTORE,
    };

    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        if !SetForegroundWindow(hwnd).as_bool() {
            SwitchToThisWindow(hwnd, true);
        }
        for _ in 0..12 {
            if GetForegroundWindow() == hwnd {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    false
}

/// 取出目录名，用作窗口标题的匹配线索。
fn project_name(cwd: &str) -> String {
    agentbell_core::util::path_last_segment(cwd).to_lowercase()
}

/// 把已在运行的 Trae 窗口带到前台，返回是否找到窗口。
///
/// Trae CN 的 Agent 窗口没有工作区，--reuse-window <目录> 无法复用这个窗口，
/// 只会另开一个 IDE 窗口；卡片点击因此优先聚焦现有窗口。多个窗口时优先标题里
/// 带项目目录名的那一个（IDE 窗口标题含文件夹名），否则取枚举到的第一个。
#[cfg(windows)]
fn focus_trae_window(cwd: &str) -> bool {
    let found = find_app_windows(&["trae cn.exe", "trae.exe"]);
    let project = project_name(cwd);
    let target = if project.is_empty() {
        None
    } else {
        found
            .iter()
            .find(|(_, title)| title.to_lowercase().contains(&project))
            .map(|(hwnd, _)| *hwnd)
    }
    .or_else(|| found.first().map(|(hwnd, _)| *hwnd));
    let Some(hwnd) = target else {
        return false;
    };
    raise_window(hwnd)
}

/// 把 DSH 桌面窗口带到前台，返回是否成功。
///
/// 只认「确实成了前台窗口」这一个结果：抬不起来就交给深链再试一次，
/// 还不行由调用方退到目录，不假装成功。
#[cfg(windows)]
fn focus_dsh_window() -> bool {
    // 主窗口属于 Electron 运行时（进程名 DSH Tauri.exe），外壳 deepseek-harness-desktop.exe
    // 只负责托管；两个都试，以实际可见的那个为准。
    let found = find_app_windows(&["dsh tauri.exe", "deepseek-harness-desktop.exe"]);
    let Some((hwnd, _)) = found.first() else {
        return false;
    };
    raise_window(*hwnd)
}

/// 自动识别终端窗口（1.3 组 1 第 4 条）：把「发起这条会话的终端窗口」带到
/// 前台，返回是否成功切过去。
///
/// 识别链（匹配规则在 core::termwin 的纯函数里）：
/// 1) 该会话上次自动切过的窗口还在、进程也没换 → 直接切，重复点击不再重猜；
/// 2) 枚举可见顶层窗口，取标题与进程线索排候选：标题含完整项目路径 >
///    含项目文件夹名 > 进程是已知终端（仅一扇才切，多扇不猜）；
/// 3) 都没有 → false，调用方按「打不开往下掉档」退到打开项目目录。
///
/// Windows 的前台锁定可能拒绝切窗口（个别窗口抬不动），同样按失败处理并
/// 在运行流水账记一笔。
#[cfg(windows)]
fn focus_terminal_window(state: &AppState, reminder: &Reminder) -> bool {
    let key = format!("{}|{}", reminder.agent, reminder.session_id);
    // 记忆优先：这个会话上次切过的窗口还活着就再来一次。
    let remembered = state.terminal_windows.lock_safe().get(&key).cloned();
    if let Some(memory) = remembered {
        let alive = hwnd_from_isize(memory.hwnd)
            .filter(|hwnd| window_process_is(*hwnd, &memory.process))
            .map(raise_window)
            .unwrap_or(false);
        if alive {
            crate::pipe::log(&format!(
                "handoff agent={} tier=window mode=auto_detect reuse ok",
                reminder.agent
            ));
            return true;
        }
        // 记忆失效（窗口关了、进程换了）：清掉重猜。
        state.terminal_windows.lock_safe().remove(&key);
    }

    let candidates = enumerate_visible_windows();
    let probes: Vec<agentbell_core::termwin::WindowProbe> = candidates
        .iter()
        .map(|(_, title, process)| agentbell_core::termwin::WindowProbe {
            title: title.clone(),
            process: process.clone(),
        })
        .collect();
    // 匹配规则（第 7 波 terminal-match-rules）：严格模式下只认已知终端/编辑器
    // 进程（内置名单 + 用户补充程序名）拥有的窗口；补充名单在两档同样生效。
    // 枚举完成后再读设置，不把设置锁带进窗口枚举。
    let rules = {
        let s = state.settings.lock_safe();
        agentbell_core::termwin::MatchRules {
            strict: s.terminal_strict_match,
            extra_exes: s.terminal_extra_exes.clone(),
        }
    };
    let Some((index, tier)) =
        agentbell_core::termwin::pick_best_window_with_rules(&probes, &reminder.cwd, &rules)
    else {
        crate::pipe::log(&format!(
            "handoff agent={} tier=window mode=auto_detect miss reason=no_candidate",
            reminder.agent
        ));
        return false;
    };
    let (hwnd, title, process) = &candidates[index];
    if !raise_window(*hwnd) {
        crate::pipe::log(&format!(
            "handoff agent={} tier=window mode=auto_detect raise_failed title={title}",
            reminder.agent
        ));
        return false;
    }
    // 真切成功了才记，且只记有标题依据的匹配（完整路径 / 文件夹名）：
    // 「唯一一扇终端」的猜测没有标题证据，万一切错了，记住它会把错误
    // 锁死整个会话——不记，下次点击重新识别（之后真终端开了就能认出来）。
    let confident = matches!(
        tier,
        agentbell_core::termwin::MatchTier::ExactPath
            | agentbell_core::termwin::MatchTier::FolderName
    );
    if confident {
        let mut mem = crate::state::lock_or_recover(&state.terminal_windows);
        if mem.len() >= 256 {
            mem.clear();
        }
        mem.insert(
            key,
            crate::state::TerminalWindowMemory {
                hwnd: hwnd.0 as isize,
                process: process.clone(),
            },
        );
    }
    crate::pipe::log(&format!(
        "handoff agent={} tier=window mode=auto_detect ok match={tier:?} title={title}",
        reminder.agent
    ));
    true
}

#[cfg(not(windows))]
fn focus_terminal_window(_state: &AppState, _reminder: &Reminder) -> bool {
    false
}

/// 从存下来的窗口编号还原句柄；编号为 0 视为没有（还原失败走重新识别）。
#[cfg(windows)]
fn hwnd_from_isize(value: isize) -> Option<windows::Win32::Foundation::HWND> {
    (value != 0).then_some(windows::Win32::Foundation::HWND(
        value as *mut core::ffi::c_void,
    ))
}

/// 核对一扇窗口的所属进程是否还是当初那个（可执行文件路径精确相等，小写）。
/// 窗口句柄被系统回收复用后指向的可能完全是别的程序，靠这一步防止张冠李戴。
#[cfg(windows)]
fn window_process_is(hwnd: windows::Win32::Foundation::HWND, process: &str) -> bool {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};

    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return false;
    }
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return false;
    };
    let mut path = [0u16; 1024];
    let mut size = path.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut size,
        )
    };
    let _ = unsafe { CloseHandle(handle) };
    ok.is_ok()
        && String::from_utf16_lossy(&path[..size as usize]).to_lowercase() == process.to_lowercase()
}

#[cfg(not(windows))]
fn focus_trae_window(_cwd: &str) -> bool {
    false
}

#[cfg(not(windows))]
fn focus_dsh_window() -> bool {
    false
}
/// Trae CN 工作区落点的「程序直达」目标：从 `trae-cn` 链接规则中读出主体路径，
/// 以项目目录为参数启动（与官方 `bin/trae-cn.cmd` 打开目录等价）。
/// 读不到登记或程序已不在时返回 None，调用方退回深链。
#[cfg(windows)]
fn trae_program_launch(cwd: &str) -> Option<(String, Vec<String>)> {
    if !std::path::Path::new(cwd.trim()).is_dir() {
        return None;
    }
    // 国内版注册 `trae-cn`，国际版注册 `trae`；都试一遍，取第一个可用的。
    for protocol in ["trae-cn", "trae"] {
        let Some(registered) = registered_protocol_command(protocol) else {
            continue;
        };
        let Some((program, args)) =
            agentbell_core::handoff::trae_direct_launch_args(&registered, cwd)
        else {
            continue;
        };
        if std::path::Path::new(&program).is_file() {
            return Some((program, args));
        }
    }
    None
}

/// 非 Windows 没有系统登记处可查：ZCode 官方在 macOS 上就是走深链
/// （`open "zcode://workspace/open?path=…"`），维持深链路径不变。
#[cfg(not(windows))]
fn zcode_program_launch(_cwd: &str) -> Option<(String, Vec<String>)> {
    None
}

#[cfg(not(windows))]
fn trae_program_launch(_cwd: &str) -> Option<(String, Vec<String>)> {
    None
}

/// 读出某个链接规则在系统登记处的原始命令行（形如 `"…\App.exe" -- "%1"`）。
/// 查询 HKCR（用户级与机器级登记的合并视图），读不到时返回 None。
#[cfg(windows)]
fn registered_protocol_command(protocol: &str) -> Option<String> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CLASSES_ROOT, RRF_RT_REG_SZ};

    let subkey = HSTRING::from(format!("{protocol}\\shell\\open\\command"));
    let mut buf = [0u16; 2048];
    let mut len = (buf.len() as u32) * 2;
    let status = unsafe {
        RegGetValueW(
            HKEY_CLASSES_ROOT,
            &subkey,
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let text = String::from_utf16_lossy(&buf[..(len as usize / 2).min(buf.len())]);
    let text = text.trim_end_matches('\0').trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// 用独立参数列表启动程序（交由 Command::args 按 Windows 规则安全转义，避免尾随反斜杠吞引号与参数注入）。
#[cfg(windows)]
fn open_program_args(program: &str, args: &[String]) -> bool {
    std::process::Command::new(program)
        .args(args)
        .spawn()
        .is_ok()
}

#[cfg(not(windows))]
fn open_program_args(_program: &str, _args: &[String]) -> bool {
    false
}

/// Win32 ShowWindow 的 SW_HIDE 常量（避免在文件顶部整体引入）。
#[cfg(windows)]
const SW_HIDE: windows::Win32::UI::WindowsAndMessaging::SHOW_WINDOW_CMD =
    windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

#[cfg(test)]
mod tests {
    use super::*;

    /// 造一条占位词齐全的提醒（第 2 波出口翻译检查用）：在既有
    /// sample_reminder 基础上把占位助手名/标签/标题/项目名换成简中占位。
    fn placeholder_reminder() -> Reminder {
        let mut reminder = sample_reminder();
        reminder.agent_name = "通用".into();
        reminder.event_label = "待处理".into();
        reminder.title = "未命名对话 · a1b2c3".into();
        reminder.project = "本机".into();
        reminder.message = "工具 Bash 请求确认：cargo test".into();
        reminder
    }

    /// 出口翻译五语（纯逻辑）：事件标签、占位助手名、占位项目名与占位标题
    /// 按语言换新；真实对话标题与外部原文（说明）原样保留；确认/跳转用的
    /// id 与落点字段不受翻译影响。
    #[test]
    fn localized_display_translates_placeholders_in_five_languages() {
        use agentbell_core::i18n::Lang;
        for lang in Lang::all() {
            let shown = localized_display(&placeholder_reminder(), lang);
            let (agent, label, title, project) = match lang {
                Lang::ZhCn => ("通用", "待处理", "未命名对话 · a1b2c3", "本机"),
                Lang::ZhTw => ("一般", "待處理", "未命名對話 · a1b2c3", "本機"),
                Lang::En => (
                    "Generic",
                    "Needs input",
                    "Unnamed conversation · a1b2c3",
                    "This device",
                ),
                Lang::Ja => ("汎用", "確認待ち", "無題の会話 · a1b2c3", "この PC"),
                Lang::Es => (
                    "General",
                    "Requiere confirmación",
                    "Conversación sin título · a1b2c3",
                    "Este equipo",
                ),
            };
            assert_eq!(shown.agent_name, agent, "{lang:?}");
            assert_eq!(shown.event_label, label, "{lang:?}");
            assert_eq!(shown.title, title, "{lang:?}");
            assert_eq!(shown.project, project, "{lang:?}");
            // 外部原文（说明）在无结构化字段时保底原样。
            assert_eq!(shown.message, "工具 Bash 请求确认：cargo test", "{lang:?}");
            // 定位与跳转字段原样。
            assert_eq!(shown.id, placeholder_reminder().id);
            assert!(!shown.privacy_masked.unwrap_or(false), "非防窥不带脱敏标记");
        }
    }

    /// 防窥 + 翻译两步合成：脱敏先换简中占位（保住旧常量），翻译再把占位
    /// 按语言换新，并带上明确的脱敏标记；英文档占位读作 Hidden。
    #[test]
    fn privacy_copy_then_localize_marks_and_translates() {
        use agentbell_core::i18n::Lang;
        let hidden = privacy_display_copy(&placeholder_reminder(), true);
        // 脱敏层保持简中常量（旧测试口径）并带标记。
        assert_eq!(hidden.project, PRIVACY_PROJECT_PLACEHOLDER);
        assert_eq!(hidden.message, "");
        assert_eq!(hidden.privacy_masked, Some(true));
        // 展示层按语言换新占位；标记原样带到窗口。
        let shown = localized_display(&hidden, Lang::En);
        assert_eq!(shown.project, "Hidden");
        assert_eq!(shown.message, "");
        assert_eq!(shown.privacy_masked, Some(true));
        let shown_tw = localized_display(&hidden, Lang::ZhTw);
        assert_eq!(shown_tw.project, "已隱藏");
    }

    /// 工具确认结构随提醒重拼（第 2 波拆传）：展示副本带结构化字段，
    /// 语言变化后同一份原始数据能拼出对应语言的句式，参数原文不翻译。
    #[test]
    fn localized_display_recomposes_tool_confirm_by_language() {
        use agentbell_core::i18n::{Lang, ToolConfirm};
        let mut reminder = placeholder_reminder();
        reminder.tool_confirm = Some(ToolConfirm {
            tool: Some("Bash".into()),
            params: vec!["cargo test".into()],
            reason: Some("跑测试".into()),
        });
        assert_eq!(
            localized_display(&reminder, Lang::ZhCn).message,
            "工具 Bash 请求确认：cargo test（跑测试）"
        );
        assert_eq!(
            localized_display(&reminder, Lang::En).message,
            "Tool Bash needs your confirmation: cargo test (跑测试)"
        );
    }

    // ---------------- 主界面一级视图与页签（三区工作台） ----------------

    /// 一级视图与页签的归一：名单内的原样保留，名单外、空串一律回默认
    /// （概览 / 待处理）——产品决定 8「重启后回默认首页」的同一套回退档。
    #[test]
    fn main_view_and_tab_normalize_to_known_ids() {
        assert_eq!(normalize_main_view("overview"), "overview");
        assert_eq!(normalize_main_view("list"), "list");
        assert_eq!(normalize_main_view("settings"), "settings");
        assert_eq!(normalize_main_view(""), "overview");
        assert_eq!(normalize_main_view("home"), "overview");
        assert_eq!(normalize_main_view("Overview"), "overview", "只认小写名单");

        assert_eq!(normalize_main_tab("pending"), "pending");
        assert_eq!(normalize_main_tab("history"), "history");
        assert_eq!(normalize_main_tab("agents"), "agents");
        assert_eq!(normalize_main_tab(""), "pending");
        assert_eq!(normalize_main_tab("done"), "pending");
    }

    /// 主界面记忆的默认值：重启后回默认首页「概览 · 待处理 · 常规」，
    /// 矩形不恢复、不最大化。
    #[test]
    fn settings_win_memory_defaults_to_overview_pending() {
        let memory = SettingsWinMemory::default();
        assert_eq!(memory.view, "overview");
        assert_eq!(memory.tab, "pending");
        assert_eq!(memory.page, crate::settings::SETTINGS_PAGE_IDS[0]);
        assert_eq!(memory.rect, None);
        assert!(!memory.maximized);
    }

    /// 主界面落点解析：显式指定以给定为准；只给页签按「打开列表」处理；
    /// 列视图没给页签时，上次停在列表才沿用上次页签，否则回默认；
    /// 非列表视图页签一律回默认；什么都没给维持上次落点。
    #[test]
    fn resolve_main_target_merges_explicit_and_memory() {
        // 显式指定以给定为准。
        assert_eq!(
            resolve_main_target(Some("list"), Some("history"), "overview", "pending"),
            ("list".to_string(), "history".to_string())
        );
        assert_eq!(
            resolve_main_target(Some("settings"), Some("history"), "overview", "pending"),
            ("settings".to_string(), "pending".to_string()),
            "页签只在列表视图有意义，非列表视图页签回默认"
        );
        // 只给页签：按「打开列表」处理。
        assert_eq!(
            resolve_main_target(None, Some("agents"), "settings", "pending"),
            ("list".to_string(), "agents".to_string())
        );
        // 列视图没给页签：上次停在列表时沿用上次页签。
        assert_eq!(
            resolve_main_target(Some("list"), None, "list", "history"),
            ("list".to_string(), "history".to_string())
        );
        // 列视图没给页签：上次停在别的视图时回默认「待处理」。
        assert_eq!(
            resolve_main_target(Some("list"), None, "overview", "agents"),
            ("list".to_string(), "pending".to_string())
        );
        // 什么都没给：维持上次落点（托盘「主界面」的纯聚焦入口）。
        assert_eq!(
            resolve_main_target(None, None, "list", "history"),
            ("list".to_string(), "history".to_string())
        );
        // 上次落点是无效旧值：回退到默认首页。
        assert_eq!(
            resolve_main_target(None, None, "weird", "weird"),
            ("overview".to_string(), "pending".to_string())
        );
    }

    /// 指令通道 open 参数校验：名单内放行、空串/缺省视为不指定放行、
    /// 名单外的值回带名单的错误提示。
    #[test]
    fn check_open_args_accepts_known_and_rejects_unknown() {
        assert!(check_open_args(None, None).is_ok());
        assert!(check_open_args(Some(""), Some("")).is_ok());
        assert!(check_open_args(Some("overview"), None).is_ok());
        assert!(check_open_args(Some("list"), Some("pending")).is_ok());
        assert!(check_open_args(Some("list"), Some("history")).is_ok());
        assert!(check_open_args(Some("list"), Some("agents")).is_ok());
        assert!(check_open_args(Some("settings"), Some("")).is_ok());

        let err = check_open_args(Some("home"), None).unwrap_err();
        assert!(err.contains("视图"), "{err}");
        assert!(err.contains("overview"), "错误里带名单：{err}");
        let err = check_open_args(Some("list"), Some("done")).unwrap_err();
        assert!(err.contains("页签"), "{err}");
        assert!(err.contains("pending"), "错误里带名单：{err}");
    }

    /// open 参数的清洗与落点口径一致：空串/全空白＝不指定（维持记忆落点，
    /// 不切回默认首页）；带前后空格的合法名落到对应视图/页签；清洗只去空格、
    /// 不洗白名单外的值。
    #[test]
    fn open_arg_cleaning_matches_check_and_lands_correctly() {
        // 空串与全空白＝不指定：校验放行、清洗后为空、落点维持记忆。
        for raw in [Some(""), Some("   ")] {
            assert!(check_open_args(raw, raw).is_ok());
            assert_eq!(clean_open_arg(raw), None);
        }
        assert_eq!(
            resolve_main_target(Some(""), Some(""), "list", "history"),
            ("list".to_string(), "history".to_string()),
            "空串不是「回默认概览」，是维持上次落点"
        );
        // 带前后空格的合法名：校验放行、清洗后按名单落位。
        let view = clean_open_arg(Some(" list "));
        let tab = clean_open_arg(Some(" history "));
        assert!(check_open_args(view, tab).is_ok());
        assert_eq!(
            resolve_main_target(view, tab, "settings", "agents"),
            ("list".to_string(), "history".to_string()),
            "带空格的合法名落到对应视图/页签，而不是被当无效值切回概览"
        );
        // 清洗只去空格：名单外的值校验照样拦截。
        assert_eq!(clean_open_arg(Some(" home ")), Some("home"));
        assert!(check_open_args(Some(" home "), None).is_err());
    }

    // ---------------- 设置窗口记忆的位置回收 ----------------

    #[test]
    fn settings_rect_inside_monitor_stays_put() {
        // 完全落在屏内：原样恢复。
        assert_eq!(
            restore_settings_rect((100, 80, 960, 680), &[(0, 0, 1920, 1080)]),
            Some((100, 80, 960, 680)),
        );
        // 落在左边那块负坐标副屏上：按重叠最多的屏算，位置照旧。
        assert_eq!(
            restore_settings_rect(
                (-1500, 100, 960, 680),
                &[(-1920, 0, 1920, 1080), (0, 0, 1920, 1080)]
            ),
            Some((-1500, 100, 960, 680)),
        );
    }

    #[test]
    fn settings_rect_off_every_monitor_is_dropped() {
        // 显示器拔掉或分辨率变小：矩形与所有屏都不相交，回 None 让窗口默认居中。
        assert_eq!(
            restore_settings_rect((5000, 200, 960, 680), &[(0, 0, 1920, 1080)]),
            None
        );
        // 拿不到显示器列表同样按不恢复处理。
        assert_eq!(restore_settings_rect((100, 80, 960, 680), &[]), None);
    }

    #[test]
    fn settings_rect_partly_offscreen_is_pulled_back() {
        // 右下角探出屏幕：左上角收回屏内，标题栏与关闭按钮都点得到。
        assert_eq!(
            restore_settings_rect((1880, 1060, 960, 680), &[(0, 0, 1920, 1080)]),
            Some((1800, 1020, 960, 680)),
        );
        // 比屏幕还大的窗口：尺寸缩到屏幕大小，左上角贴屏。
        assert_eq!(
            restore_settings_rect((0, 0, 3000, 2000), &[(0, 0, 1920, 1080)]),
            Some((0, 0, 1920, 1080)),
        );
        // 负坐标一侧探出去：同样拉回到屏的左上角以内。
        assert_eq!(
            restore_settings_rect((-900, -400, 960, 680), &[(0, 0, 1920, 1080)]),
            Some((0, 0, 960, 680)),
        );
    }

    #[test]
    fn settings_rect_lands_on_monitor_with_most_overlap() {
        // 骑在两块屏之间：落在重叠更多的那块屏上，并按那块屏的范围收回。
        let monitors = [(-1920, 0, 1920, 1080), (0, 0, 1280, 720)];
        // 大部分在右边主屏：按主屏收回，左上角不再探进副屏。
        assert_eq!(
            restore_settings_rect((-100, 50, 960, 680), &monitors),
            Some((0, 50, 960, 680)),
        );
        // 大部分在左边副屏：留在副屏上，位置照旧。
        assert_eq!(
            restore_settings_rect((-700, 50, 960, 680), &monitors),
            Some((-700, 50, 960, 680)),
        );
    }

    // ---------------- 全屏感知（3.5） ----------------

    #[test]
    fn fullscreen_requires_exact_rect_match() {
        // 窗口矩形与显示器矩形完全重合才算铺满整块屏幕。
        assert!(is_fullscreen_rects(
            (0, 0, 1920, 1080),
            Some((0, 0, 1920, 1080))
        ));
        // 多显示器里坐标为负的那块屏同样按矩形重合判定。
        assert!(is_fullscreen_rects(
            (-1920, 0, 0, 1080),
            Some((-1920, 0, 0, 1080))
        ));

        // 最大化窗口带着看不见的调整边框（约 8 像素）：不算全屏，不误静音。
        assert!(!is_fullscreen_rects(
            (-8, -8, 1928, 1088),
            Some((0, 0, 1920, 1080))
        ));
        // 工作区大小的窗口（留了任务栏）不算全屏。
        assert!(!is_fullscreen_rects(
            (0, 0, 1920, 1040),
            Some((0, 0, 1920, 1080))
        ));
        // 一边差一像素也不算。
        assert!(!is_fullscreen_rects(
            (0, 0, 1920, 1079),
            Some((0, 0, 1920, 1080))
        ));

        // 显示器矩形取不到（查询失败、特殊窗口）：一律按非全屏——宁可不静音也不误静音。
        assert!(!is_fullscreen_rects((0, 0, 1920, 1080), None));
    }

    // ---------------- 键鼠空闲（1.3-2） ----------------

    #[test]
    fn input_idle_secs_counts_seconds_and_survives_tick_wrap() {
        assert_eq!(input_idle_secs(1_000, 61_000), 60);
        assert_eq!(input_idle_secs(500, 999), 0, "不足一秒按 0 秒");
        assert_eq!(input_idle_secs(999, 1_000), 0);
        // 计数值约 49.7 天绕回一次：绕回后差值仍是真实经过的秒数，
        // 而不是「计数值一大一小」直觉下的天文数字。
        let near_wrap = u32::MAX - 1_000;
        assert_eq!(input_idle_secs(near_wrap, 2_000), 3);
    }

    // ---------------- 提醒界面主题（形态细节 3） ----------------

    #[test]
    fn ui_theme_mode_names_cover_three_tiers() {
        // 跟随系统传 system：页面把 color-scheme 交回样式表，由框架跟系统走。
        assert_eq!(ui_theme_mode(UiTheme::FollowSystem), "system");
        assert_eq!(ui_theme_mode(UiTheme::Dark), "dark");
        assert_eq!(ui_theme_mode(UiTheme::Light), "light");
    }

    // ---------------- 点击卡片的「打开项目」落点（本次任务 1） ----------------

    #[test]
    fn workspace_open_plan_matches_tiers() {
        // 会话档助手（WorkBuddy/Codex/Qoder）选「打开项目」：清掉会话标识后
        // 落到目录档，走既有落点链（程序直达/目录兜底/终端窗口识别）。
        // 计划函数不收会话标识——「打开项目」刻意不参与会话级深链。
        assert_eq!(
            workspace_open_plan("workbuddy", "E:\\proj"),
            WorkspaceOpen::HandoffChain
        );
        // 没有项目目录可开：退回「打开对话」的默认落点。
        assert_eq!(
            workspace_open_plan("workbuddy", ""),
            WorkspaceOpen::SessionFallback
        );
        // DSH 只有应用档（清掉会话仍是应用档）：有目录直接开文件夹，没有目录
        // 退回打开对话——至少点了有反应。
        assert_eq!(
            workspace_open_plan("dsh", "E:\\proj"),
            WorkspaceOpen::Directory("E:\\proj".into())
        );
        assert_eq!(
            workspace_open_plan("dsh", ""),
            WorkspaceOpen::SessionFallback
        );
        // ZCode/Trae 的工作区深链原样保留（清掉会话标识不影响这两档）。
        assert_eq!(
            workspace_open_plan("zcode", "E:\\proj"),
            WorkspaceOpen::HandoffChain
        );
        assert_eq!(
            workspace_open_plan("trae", "E:\\proj"),
            WorkspaceOpen::HandoffChain
        );
        // 没接深链的助手有项目目录：落到目录档走既有落点链。
        assert_eq!(
            workspace_open_plan("claudecode", "E:\\repo"),
            WorkspaceOpen::HandoffChain
        );
    }

    #[test]
    fn workspace_open_plan_rejects_unsafe_dsh_cwd() {
        for bad in [
            "relative\\dir",
            r"\\server\share",
            "https://example.com",
            "-flag",
            "E:\\proj\nnext",
        ] {
            assert_eq!(
                workspace_open_plan("dsh", bad),
                WorkspaceOpen::SessionFallback,
                "unsafe cwd should fall back: {bad:?}"
            );
        }
        assert_eq!(
            workspace_open_plan("dsh", "  E:\\proj  "),
            WorkspaceOpen::Directory("E:\\proj".into())
        );
    }

    #[test]
    fn card_blank_click_ack_targets_explicit_id_in_current_scope() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let st = AppState::new(tx);
        {
            let mut s = st.settings.lock_safe();
            s.card_click_action = CardClickAction::Ack;
            s.ack_scope = crate::settings::AckScope::Current;
        }
        st.handle_event(
            serde_json::json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-blank-1", "title_hint": "blank-1"
            }),
            crate::state::EventOrigin::Live,
        );
        st.handle_event(
            serde_json::json!({
                "kind": "event", "agent": "workbuddy", "event": "needs_input",
                "session_id": "s-blank-2", "title_hint": "blank-2"
            }),
            crate::state::EventOrigin::Live,
        );
        let items = st.pending_items();
        assert_eq!(items.len(), 2);
        let first_id = items[0].id.clone();
        let second_id = items[1].id.clone();
        card_blank_click_inner(&st, Some(first_id));
        let left = st.pending_items();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, second_id);
    }

    #[test]
    fn exe_matches_name_requires_path_boundary() {
        assert!(exe_matches_name(
            r"C:\Apps\Trae CN\Trae CN.exe",
            "trae cn.exe"
        ));
        assert!(!exe_matches_name(
            r"C:\Apps\fake-trae cn.exe",
            "trae cn.exe"
        ));
        assert!(exe_matches_name(
            r"C:\Apps\DSH\DSH Tauri.exe",
            "dsh tauri.exe"
        ));
        assert!(!exe_matches_name(
            r"C:\Apps\my-dsh tauri.exe",
            "dsh tauri.exe"
        ));
        assert!(exe_matches_name("trae.exe", "trae.exe"));
        assert!(!exe_matches_name(r"C:\Apps\mytrae.exe", "trae.exe"));
    }

    // ---------------- 防窥模式（第 3 波 card-privacy-hide-details） ----------------

    fn sample_reminder() -> Reminder {
        Reminder {
            id: "r1".into(),
            agent: "zcode".into(),
            agent_name: "ZCode".into(),
            event: "needs_input".into(),
            event_label: "需要确认".into(),
            level: 2,
            title: "修复登录页".into(),
            project: "agentbell".into(),
            session_id: "s-123".into(),
            session_short: "s-12".into(),
            cwd: r"E:\proj".into(),
            handoff: "session".into(),
            message: "请确认参数 --dry-run".into(),
            occurred_at: "2026-01-01T00:00:00Z".into(),
            duplicates: 2,
            transient: false,
            tool_confirm: None,
            privacy_masked: None,
        }
    }

    #[test]
    fn privacy_display_copy_hides_only_message_and_project_when_on() {
        let reminder = sample_reminder();
        let shown = privacy_display_copy(&reminder, true);
        // 露信息的那两个格子被换掉：正文清空、项目名换成占位。
        assert_eq!(shown.message, "", "正文详情应清空");
        assert_eq!(
            shown.project, PRIVACY_PROJECT_PLACEHOLDER,
            "项目名应换成占位"
        );
        assert!(shown.message.is_empty(), "页面靠空正文隐藏整格");

        // 其余字段全部原样：标题、助手、类型、级别、跳转落点、重复计数都不动。
        assert_eq!(shown.title, reminder.title);
        assert_eq!(shown.agent_name, reminder.agent_name);
        assert_eq!(shown.event_label, reminder.event_label);
        assert_eq!(shown.level, reminder.level);
        assert_eq!(shown.id, reminder.id);
        assert_eq!(shown.handoff, reminder.handoff);
        assert_eq!(shown.duplicates, reminder.duplicates);
        assert_eq!(shown.session_id, reminder.session_id);
        assert_eq!(shown.cwd, reminder.cwd);
        assert_eq!(shown.event, reminder.event);
        assert_eq!(shown.occurred_at, reminder.occurred_at);

        // 原始数据不被改动：确认、跳转、留底、语音都还拿得到完整内容。
        assert_eq!(reminder.message, "请确认参数 --dry-run");
        assert_eq!(reminder.project, "agentbell");
    }

    #[test]
    fn privacy_display_copy_off_keeps_everything_identical() {
        let reminder = sample_reminder();
        let shown = privacy_display_copy(&reminder, false);
        // 关（默认）时整份副本与原数据逐字段一致——现状行为不变。
        assert_eq!(
            serde_json::to_string(&shown).unwrap(),
            serde_json::to_string(&reminder).unwrap()
        );
    }

    /// 待处理列表的批量脱敏（第 3 波）：逐条走同一套规则，条数不变；
    /// 防窥关着时批量副本与原清单逐字段一致。
    #[test]
    fn privacy_display_copy_applies_per_item_in_list() {
        let mut a = sample_reminder();
        a.id = "a".into();
        let mut b = sample_reminder();
        b.id = "b".into();
        b.message = String::new();
        b.project = String::new();
        let items = vec![a.clone(), b.clone()];

        let shown: Vec<Reminder> = items
            .iter()
            .map(|reminder| privacy_display_copy(reminder, true))
            .collect();
        assert_eq!(shown.len(), items.len());
        assert_eq!(shown[0].message, "", "有正文的条目也要清空");
        assert_eq!(shown[0].project, PRIVACY_PROJECT_PLACEHOLDER);
        assert_eq!(shown[1].message, "", "本来没正文的条目保持为空");
        assert_eq!(
            shown[1].project, PRIVACY_PROJECT_PLACEHOLDER,
            "空项目名同样换成占位，页面不留「本机」的假象"
        );

        let shown: Vec<Reminder> = items
            .iter()
            .map(|reminder| privacy_display_copy(reminder, false))
            .collect();
        assert_eq!(
            serde_json::to_string(&shown).unwrap(),
            serde_json::to_string(&items).unwrap(),
            "防窥关着时批量副本与原清单一致"
        );
    }

    // ---------------- 托盘左键动作（第 4 波 tray-left-click-action） ----------------

    /// 左键动作的判定分支：智能切换（默认）沿用改动前写死的规则——0/1 条显示
    /// 最后一条、2 条起开列表；其余档固定走单一入口，不看待处理数量。
    #[test]
    fn tray_click_target_smart_and_fixed_actions() {
        use crate::settings::TrayClickAction;
        // 智能切换：与改动前 on_tray_icon_event 写死的判断逐条一致。
        assert_eq!(
            tray_click_target(TrayClickAction::Smart, 0),
            TrayClickTarget::ShowLast
        );
        assert_eq!(
            tray_click_target(TrayClickAction::Smart, 1),
            TrayClickTarget::ShowLast
        );
        assert_eq!(
            tray_click_target(TrayClickAction::Smart, 2),
            TrayClickTarget::PendingList
        );
        assert_eq!(
            tray_click_target(TrayClickAction::Smart, 9),
            TrayClickTarget::PendingList
        );
        // 固定档：无论当时挂着几条待处理，点了就是对应入口。
        assert_eq!(
            tray_click_target(TrayClickAction::PendingList, 0),
            TrayClickTarget::PendingList
        );
        assert_eq!(
            tray_click_target(TrayClickAction::History, 5),
            TrayClickTarget::History
        );
        assert_eq!(
            tray_click_target(TrayClickAction::Settings, 0),
            TrayClickTarget::Settings
        );
        assert_eq!(
            tray_click_target(TrayClickAction::TogglePause, 3),
            TrayClickTarget::TogglePause
        );
    }
}
