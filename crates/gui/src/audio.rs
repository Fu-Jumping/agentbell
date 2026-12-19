use agentbell_core::i18n::Lang;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

/// 本机朗读人声的信息：`id` 是写入设置的标识，`name` 是下拉框展示的人名，
/// `lang` 是这个人声所属的语种（第 4 波：前端下拉框据此区分简中/繁中/英文）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct VoiceInfo {
    pub id: String,
    pub name: String,
    pub lang: Lang,
}

#[derive(Debug, Clone)]
pub enum AudioJob {
    /// 提示音。`file` 为自定义音频，None 表示系统默认提示音；`level` 决定默认音的轻重。
    /// `volume` 是固定音量（1–100，2.4），只随自定义音频下发——系统默认音没有
    /// 音量旋钮；None 表示跟随 Windows 当前音量（播放端不做额外衰减）。
    Sound {
        level: u8,
        file: Option<PathBuf>,
        volume: Option<u8>,
    },
    /// 急促的双响（连响报警用）：两声系统提示音，间隔约 0.15 秒。
    Alarm { level: u8 },
    /// volume 为 0–100 的语音音量；`voice` 为本机嗓音标识（None = 「系统默认
    /// （跟随语言）」，第 4 波起播放端按 `lang` 挑匹配语种的桌面人声，都挑不到
    /// 才回真正的系统默认人声），`rate` 为 Windows 朗读接口的语速（-10 最慢到
    /// 10 最快）。`lang` 是发起这次播报时的当前生效语种（第 4 波）：Windows
    /// 朗读接口与 Linux 朗读命令都按它执行，不再写死中文。
    /// `interrupt` 是多条语音撞车时的播报方式（第 2 波）：true 表示打断式——
    /// 念这句之前先清掉排队的旧语音、打断正在念的前一句，只听最新一条；
    /// false 表示依次念完（现状），老老实实排在后面。
    Speak {
        text: String,
        volume: u8,
        voice: Option<String>,
        rate: i32,
        interrupt: bool,
        lang: Lang,
    },
}

pub fn spawn(rx: Receiver<AudioJob>) {
    std::thread::Builder::new()
        .name("agentbell-audio".into())
        .spawn(move || run(rx))
        .ok();
}

/// 本机已装的「程序支持的五种语言」朗读人声（简中/繁中/英文/日文/西文，第 4 波起也供设置页
/// 「嗓音」下拉使用，条目带语种标识）：导入设置的嗓音校验用同一份名单——只认
/// 中文人声会让带英文人声、语言档切到英文的机器把导入文件里合法的嗓音误判成
/// 「本机没有」而清掉。失败返回空列表（此时导入校验不动原值，交给播放端按
/// 现有路数退回）。
pub fn list_supported_voices() -> Vec<VoiceInfo> {
    imp::list_supported_voices()
}

/// 朗读文本清洗：去掉控制字符与 NUL，限制长度，防止畸形文本拖住音频线程。
fn sanitize_speech_text(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .filter(|c| !c.is_control() || *c == ' ')
        .collect();
    agentbell_core::util::truncate(cleaned.trim(), 500)
}

#[allow(dead_code)]
fn unix_afplay_volume_arg(volume: Option<u8>) -> Option<String> {
    let v = volume?;
    if v >= 100 {
        return None;
    }
    Some(format!("{:.2}", v.clamp(1, 99) as f32 / 100.0))
}

#[allow(dead_code)]
fn unix_macos_say_rate(rate: i32) -> u32 {
    (170 + rate.clamp(-10, 10) * 8) as u32
}

#[allow(dead_code)]
fn unix_espeak_rate_and_amp(rate: i32, volume: u8) -> (u32, u32) {
    let speed = (160 + rate.clamp(-10, 10) * 8) as u32;
    let amp = (volume.clamp(1, 100) as u32) * 2;
    (speed, amp)
}

#[allow(dead_code)]
fn unix_spd_say_rate(rate: i32) -> i32 {
    rate.clamp(-10, 10) * 10
}

#[allow(dead_code)]
fn unix_espeak_voice_code(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "en",
        Lang::Ja => "ja",
        Lang::Es => "es",
        _ => "zh",
    }
}

#[cfg(windows)]
mod imp {
    use super::{AudioJob, VoiceInfo};
    use agentbell_core::i18n::Lang;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::sync::mpsc::{Receiver, RecvTimeoutError};
    use std::time::Duration;
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Media::Audio::{
        PlaySoundW, SND_ASYNC, SND_FILENAME, SND_MEMORY, SND_NODEFAULT, SND_SYNC,
    };
    use windows::Win32::Media::Multimedia::{mciGetErrorStringW, mciSendStringW};
    use windows::Win32::Media::Speech::{
        ISpDataKey, ISpObjectToken, ISpObjectTokenCategory, ISpVoice, SpObjectTokenCategory,
        SpVoice, SPF_ASYNC, SPF_DEFAULT, SPF_IS_NOT_XML, SPF_PURGEBEFORESPEAK, SPRS_IS_SPEAKING,
        SPVOICESTATUS,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::System::Diagnostics::Debug::MessageBeep;
    use windows::Win32::UI::WindowsAndMessaging::{
        MB_ICONASTERISK, MB_ICONEXCLAMATION, MB_ICONHAND, MESSAGEBOX_STYLE,
    };

    /// MCI 别名，播放自定义音频时占用；同一时刻只放一个。
    const ALIAS: &str = "agentbell_alert";

    /// 带音量播放一次的结果（2.4）：调用方据此决定是否继续占着 MCI 别名、
    /// 要不要退回系统提示音。
    pub enum Outcome {
        /// MCI 别名已打开并开始播放，放完后要关掉。
        Holding,
        /// 已经出声（含 WAV 全音量降级重放），不必再补系统提示音。
        Played,
        /// 没放出来，调用方退回系统提示音。
        Failed,
    }
    /// Windows 语音接口里「朗读人声」这一类的注册表位置（SAPI5 约定）。
    const SPCAT_VOICES: &str = "HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Speech\\Voices";

    /// COM 套间守卫：只有 CoInitializeEx 返回 S_OK 或 S_FALSE 时才在作用域结束时 CoUninitialize。
    struct ComGuard(bool);
    impl ComGuard {
        fn init_sta() -> Self {
            // SAFETY: 仅初始化当前线程 COM 套间。
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            Self(hr.0 == 0 || hr.0 == 1)
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: 与同一线程的成功 CoInitializeEx 配对调用。
                unsafe { CoUninitialize() };
            }
        }
    }

    /// 朗读任务入口：Windows 与非 Windows 共用同一套控制字符清洗与长度截断。
    pub fn run(rx: Receiver<AudioJob>) {
        let _com = ComGuard::init_sta();

        let voice: Option<ISpVoice> = unsafe { CoCreateInstance(&SpVoice, None, CLSCTX_ALL).ok() };
        // 当前嗓音对应的（标识, 语种）组合：任务要求和上次不同（或回默认）时
        // 才重新解析，换一次嗓音只查一次本机列表，不逐句去翻。语种进缓存键
        // 是「系统默认（跟随语言）」档的要求（第 4 波）：语种一变就要按新语种
        // 重挑人声。
        let mut loaded_voice: Option<(Option<String>, Lang)> = None;
        // 本机五语人声清单的懒加载缓存（第 4 波）：「跟随语言」挑人声第一次
        // 需要时枚举一次（涉及 COM 注册表），之后同进程内复用，不逐句翻列表。
        let mut scanned: Option<Vec<(String, Lang)>> = None;

        // MCI 播放期间会占着音频文件。放完就关掉别名，否则用户换一个同名音频时
        // 会撞上「文件正被占用」，我们自己的副本也删不掉。
        let mut holding = false;
        // 打断式语音（第 2 波）是异步启动的：发起后发声线程不再被它堵住，
        // 边轮询是否念完边继续收任务，新来的打断语音随时能把前一句掐掉。
        let mut async_speaking = false;
        loop {
            // 有任何一件事没完（MCI 占着文件 / 正在异步朗读）就用带超时的收发，
            // 让新任务与「放完了」的判定都有机会被看见；否则照旧阻塞等待。
            let job = if holding || async_speaking {
                match rx.recv_timeout(Duration::from_millis(150)) {
                    Ok(job) => Some(job),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match rx.recv() {
                    Ok(job) => Some(job),
                    Err(_) => break,
                }
            };

            match job {
                Some(AudioJob::Sound {
                    level,
                    file,
                    volume,
                }) => {
                    if holding {
                        let _ = mci(&format!("close {ALIAS}"));
                    }
                    holding = play_sound(level, file.as_deref(), volume);
                }
                Some(AudioJob::Alarm { level }) => {
                    if holding {
                        let _ = mci(&format!("close {ALIAS}"));
                        holding = false;
                    }
                    play_double_beep(level);
                }
                Some(AudioJob::Speak {
                    text,
                    volume,
                    voice: wanted,
                    rate,
                    interrupt,
                    lang,
                }) => {
                    let safe_text = super::sanitize_speech_text(&text);
                    if safe_text.is_empty() || volume == 0 {
                        continue;
                    }
                    if let Some(sp) = &voice {
                        // 参数先行、发声在后（第 2 波打断模式的要求）：音量、语速
                        // 与嗓音都改完，最后才让新的语音出口——正在被停止的旧语音
                        // 不会撞上改到一半的参数。
                        unsafe {
                            let _ = sp.SetVolume(volume.clamp(1, 100) as u16);
                            // 语速按 SAPI 范围 [-10, 10] 收边，防止越界值。
                            let _ = sp.SetRate(rate.clamp(-10, 10));
                        }
                        // 嗓音按任务携带的标识执行；「系统默认（跟随语言）」档
                        // （没指定标识）按任务携带的语种挑匹配桌面人声（第 4 波），
                        // 都挑不到才回真正的系统默认人声。
                        let effective = match wanted.as_deref() {
                            Some(id) => Some(id.to_string()),
                            None => {
                                let list = scanned.get_or_insert_with(voice_id_lang_pairs);
                                pick_voice_for_lang(lang, list)
                            }
                        };
                        if loaded_voice.as_ref() != Some(&(effective.clone(), lang)) {
                            let token = resolve_voice_token(effective.as_deref());
                            unsafe {
                                let _ = sp.SetVoice(token.as_ref());
                            }
                            loaded_voice = Some((effective, lang));
                        }
                        speak(sp, &safe_text, interrupt);
                        // 打断式语音异步跑：发起后线程继续收任务；普通语音
                        // 仍是同步念完才回来，与本项改动之前完全一致。
                        async_speaking = interrupt;
                    }
                }
                None => {}
            }

            if holding && mci_finished() {
                let _ = mci(&format!("close {ALIAS}"));
                holding = false;
            }
            // 异步朗读到点了就收摊：下一个任务照常接续（提示音、或下一条语音）。
            if async_speaking {
                match &voice {
                    Some(sp) if voice_speaking(sp) => {}
                    _ => async_speaking = false,
                }
            }
        }

        // 退出时先放开自定义音频文件句柄，再显式释放 COM 对象，最后由 _com 析构执行 CoUninitialize。
        let _ = mci(&format!("close {ALIAS}"));
        drop(voice);
    }

    /// 按任务携带的嗓音标识解析出人声对象；没指定或找不到时返回 None（系统默认人声）。
    fn resolve_voice_token(id: Option<&str>) -> Option<ISpObjectToken> {
        let id = id?;
        match find_voice_token(id) {
            Some(token) => Some(token),
            None => {
                crate::pipe::log(&format!("voice token missing id={id}"));
                None
            }
        }
    }

    /// 在本机嗓音列表里找出指定标识的那一个。必须在已初始化 COM 的线程上调用。
    fn find_voice_token(id: &str) -> Option<ISpObjectToken> {
        let category: ISpObjectTokenCategory =
            unsafe { CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_ALL).ok() }?;
        let cat_id = HSTRING::from(SPCAT_VOICES);
        unsafe { category.SetId(&cat_id, false).ok()? };
        let tokens = unsafe { category.EnumTokens(PCWSTR::null(), PCWSTR::null()).ok()? };
        loop {
            let mut token: Option<ISpObjectToken> = None;
            let mut fetched = 0u32;
            unsafe { tokens.Next(1, &mut token, Some(&mut fetched)) }.ok()?;
            if fetched == 0 {
                return None;
            }
            let token = token?;
            let Ok(raw) = (unsafe { token.GetId() }) else {
                continue;
            };
            let found = match unsafe { raw.to_string() } {
                Ok(token_id) => token_id == id,
                Err(_) => false,
            };
            unsafe { CoTaskMemFree(Some(raw.0 as *mut core::ffi::c_void)) };
            if found {
                return Some(token);
            }
        }
    }

    /// 本机已装的「五语可用人声」（简中/繁中/英文/日文/西文，条目带语种标识，第 4 波）：
    /// 设置页「嗓音」下拉与导入设置的嗓音校验共用这份名单；枚举涉及 COM，
    /// 必须 STA 套间：照选文件框的做法单开一个线程，2 秒内拿不到结果就当
    /// 空列表，别把设置页卡住。
    pub fn list_supported_voices() -> Vec<VoiceInfo> {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("agentbell-list-voices".into())
            .spawn(move || {
                let _ = tx.send(enumerate_voices());
            })
            .is_ok();
        if !spawned {
            return Vec::new();
        }
        rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default()
    }

    /// 「系统默认（跟随语言）」挑人声用的本机五语人声清单（标识, 语种）：
    /// 复用同一套枚举，播放线程内调用（已在 COM 套间），不再单开线程。
    fn voice_id_lang_pairs() -> Vec<(String, Lang)> {
        enumerate_voices()
            .into_iter()
            .map(|v| (v.id, v.lang))
            .collect()
    }

    /// 枚举本机受支持的五语朗读人声（简中/繁中/英文/日文/西文）：每个条目按语言属性
    /// 现场算出语种（`voice_lang`），认不出的语种当场筛掉——设置页下拉与
    /// 「跟随语言」挑人声都只需要这五档。
    fn enumerate_voices() -> Vec<VoiceInfo> {
        let _com = ComGuard::init_sta();
        let out = (|| -> Option<Vec<VoiceInfo>> {
            let category: ISpObjectTokenCategory =
                unsafe { CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_ALL).ok() }?;
            let cat_id = HSTRING::from(SPCAT_VOICES);
            unsafe { category.SetId(&cat_id, false).ok()? };
            let tokens = unsafe { category.EnumTokens(PCWSTR::null(), PCWSTR::null()).ok()? };
            let mut out = Vec::new();
            loop {
                let mut token: Option<ISpObjectToken> = None;
                let mut fetched = 0u32;
                if unsafe { tokens.Next(1, &mut token, Some(&mut fetched)) }.is_err() {
                    break;
                }
                if fetched == 0 {
                    break;
                }
                let Some(token) = token else {
                    continue;
                };

                // 展示名优先用 Attributes\Name（如「Microsoft Huihui Desktop」），
                // 其次用注册表默认值，最后退回标识本身，保证下拉框总有字可显示。
                let attrs = unsafe { token.OpenKey(w!("Attributes")) }.ok();
                let name = attrs
                    .as_ref()
                    .and_then(|k| unsafe { read_string(k, w!("Name")) })
                    .or_else(|| unsafe { read_string(&token, PCWSTR::null()) })
                    .unwrap_or_default();

                // 语言属性形如 "804;Chinese (Simplified) (People's Republic of China)"：
                // 分号前是十六进制语言 ID，映射不出支持语种的（法语等人声）不收。
                let language = attrs
                    .as_ref()
                    .and_then(|k| unsafe { read_string(k, w!("Language")) })
                    .unwrap_or_default();
                let Some(lang) = voice_lang(&language) else {
                    continue;
                };

                let Ok(raw_id) = (unsafe { token.GetId() }) else {
                    continue;
                };
                let id = unsafe { raw_id.to_string() }.unwrap_or_default();
                unsafe { CoTaskMemFree(Some(raw_id.0 as *mut core::ffi::c_void)) };
                out.push(VoiceInfo { id, name, lang });
            }
            Some(out)
        })();
        out.unwrap_or_default()
    }

    /// 读出语音注册表里的一项字符串值，并释放系统分配的缓冲。
    unsafe fn read_string(key: &ISpDataKey, name: PCWSTR) -> Option<String> {
        let raw = unsafe { key.GetStringValue(name) }.ok()?;
        let text = unsafe { raw.to_string() }.unwrap_or_default();
        unsafe { CoTaskMemFree(Some(raw.0 as *mut core::ffi::c_void)) };
        Some(text)
    }

    /// 朗读人声的语言属性 → 程序支持的五语（第 4 波，纯逻辑供自动检查）。
    /// 属性形如 "804;Chinese (Simplified)"：分号前是十六进制语言 ID——中文主语言
    /// （低 10 位 0x04）按繁中白名单/其余简中的口径细分（复用 core 的
    /// [`Lang::from_langid`] 同一套映射），日语主语言 0x11（411 等）、西班牙语
    /// 主语言 0x0A（C0A / 80A / 40A 等）各归各档；英文主语言 0x09（409/809/C09…）
    /// 归英文；ID 解析不了再看有没有 zh / ja / es / en 字样（老注册表值的兜底口径）。
    /// 认不出的语种返回 None，由调用方筛掉。
    pub fn voice_lang(value: &str) -> Option<Lang> {
        let first = value.split([';', ',']).next().unwrap_or("").trim();
        if let Ok(raw) = u32::from_str_radix(first, 16) {
            return match raw & 0x03ff {
                0x04 => Some(agentbell_core::i18n::lang_from_langid(raw as u16)),
                0x09 => Some(Lang::En), // 英语主语言（en-US 409 / en-GB 809 / …）
                0x11 => Some(Lang::Ja), // 日语主语言（ja-JP 411 / …）
                0x0A => Some(Lang::Es), // 西班牙语主语言（es-ES C0A / es-MX 80A / …）
                _ => None,
            };
        }
        let lower = value.to_ascii_lowercase();
        if lower.contains("zh") {
            // 带地区或写法的繁中标记（TW/HK/MO/Hant）归繁中，其余中文归简中。
            return Some(
                if ["tw", "hk", "mo", "hant"]
                    .iter()
                    .any(|mark| lower.contains(mark))
                {
                    Lang::ZhTw
                } else {
                    Lang::ZhCn
                },
            );
        }
        // 英文按开头判（"English …" / "en-US"）：用「含 en」会把 French 这类
        // 恰好带 en 字样的语言误收进来。
        if lower.starts_with("en") || lower.starts_with("english") {
            return Some(Lang::En);
        }
        // 日语与西班牙语：只认语种名与带连字符/下划线的地区代码（"Japanese" /
        // "ja-JP" / "Spanish" / "es-ES" / "es-MX"）。裸代码前缀不能单独用——
        // "Estonian" 以 es 开头，会被误当成西班牙语。
        if lower.starts_with("japanese") || lower.starts_with("ja-") || lower.starts_with("ja_") {
            return Some(Lang::Ja);
        }
        if lower.starts_with("spanish") || lower.starts_with("es-") || lower.starts_with("es_") {
            return Some(Lang::Es);
        }
        None
    }

    /// 「系统默认（跟随语言）」的人声挑选（第 4 波，纯逻辑供自动检查）：
    /// 按当前生效语种在桌面人声清单里挑最合适的一个，挑不到返回 None
    /// （回真正的系统默认人声）。优先级与拍板口径一致：
    /// - 简中：优先 zh-CN（简中人声）；本机没装简中人声时退繁中人声——繁中
    ///   人声同是普通话，比退回常为英文的系统默认人声（念中文基本无声）更能出声；
    /// - 繁中：优先 zh-TW / zh-HK（繁中人声），找不到退 zh-CN；
    /// - 英文：优先 en-*（英文人声）；
    /// - 日语：优先 ja-*（日语人声）；本机没装日语人声时不再退其他语种——
    ///   别的语种人声念日语基本无声，交给系统默认人声按现状兜住；
    /// - 西班牙语：优先 es-*（西班牙语人声），同日语口径。
    pub fn pick_voice_for_lang(lang: Lang, voices: &[(String, Lang)]) -> Option<String> {
        let find = |want: Lang| {
            voices
                .iter()
                .find(|(_, l)| *l == want)
                .map(|(id, _)| id.clone())
        };
        match lang {
            Lang::En => find(Lang::En),
            Lang::Ja => find(Lang::Ja),
            Lang::Es => find(Lang::Es),
            Lang::ZhTw => find(Lang::ZhTw).or_else(|| find(Lang::ZhCn)),
            Lang::ZhCn => find(Lang::ZhCn).or_else(|| find(Lang::ZhTw)),
        }
    }

    fn beep_type(level: u8) -> MESSAGEBOX_STYLE {
        match level {
            2 => MB_ICONEXCLAMATION,
            3 => MB_ICONHAND,
            _ => MB_ICONASTERISK,
        }
    }

    /// 急促的双响：两声系统提示音之间只隔约 0.15 秒，连响报警用。
    fn play_double_beep(level: u8) {
        unsafe {
            let _ = MessageBeep(beep_type(level));
        }
        std::thread::sleep(Duration::from_millis(150));
        unsafe {
            let _ = MessageBeep(beep_type(level));
        }
    }

    /// 自定义音频放不出来（文件损坏、缺少解码器）时退回系统提示音，
    /// 保证提醒在任何情况下都有声音，而不是静悄悄地过去。
    /// 返回 true 表示 MCI 别名正占着音频文件，调用方要在放完后关掉。
    fn play_sound(level: u8, file: Option<&Path>, volume: Option<u8>) -> bool {
        if let Some(path) = file {
            if let Some(percent) = volume {
                match play_with_volume(path, percent) {
                    Outcome::Holding => return true,
                    Outcome::Played => return false,
                    Outcome::Failed => {} // 放不出来：落到下面的系统提示音
                }
            } else if play_file(path) {
                return !is_wav(path);
            }
        }
        unsafe {
            let _ = MessageBeep(beep_type(level));
        }
        false
    }

    fn is_wav(path: &Path) -> bool {
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("wav"))
            .unwrap_or(false)
    }

    pub fn play_file(path: &Path) -> bool {
        if !path.is_file() {
            crate::pipe::log(&format!("sound missing path={}", path.display()));
            return false;
        }
        // PlaySound 对坏文件会「假成功」——返回 TRUE 却不出声，所以先自己看一眼头。
        if is_wav(path) && !looks_like_wav(path) {
            crate::pipe::log(&format!("sound invalid wav path={}", path.display()));
            return false;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        let played = if is_wav(path) {
            play_wav(path)
        } else {
            play_mci(path, &ext)
        };
        if !played {
            crate::pipe::log(&format!("sound failed path={}", path.display()));
        }
        played
    }

    fn looks_like_wav(path: &Path) -> bool {
        use std::io::Read;
        let mut head = [0u8; 12];
        match std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)) {
            Ok(()) => &head[0..4] == b"RIFF" && &head[8..12] == b"WAVE",
            Err(_) => false,
        }
    }

    /// WAV 走 PlaySound：异步、不占文件句柄，也不需要维护 MCI 别名。
    fn play_wav(path: &Path) -> bool {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            PlaySoundW(
                PCWSTR(wide.as_ptr()),
                None,
                SND_FILENAME | SND_ASYNC | SND_NODEFAULT,
            )
        }
        .as_bool()
    }

    /// MP3 等走 MCI（Windows 自带 mpegvideo 设备），异步播放。
    /// 别名一直开到下一次播放或线程退出，中途关闭会把声音掐断。
    fn play_mci(path: &Path, ext: &str) -> bool {
        if !mci_open(path, ext) {
            return false;
        }
        let play = mci(&format!("play {ALIAS}"));
        if play != 0 {
            crate::pipe::log(&format!(
                "sound mci play {} {}",
                mci_text(play),
                path.display()
            ));
            let _ = mci(&format!("close {ALIAS}"));
            return false;
        }
        true
    }

    /// 打开 MCI 别名（MP3 指定 mpegvideo 设备，其余按扩展名自动识别，WAV 即
    /// waveaudio）。成功后由调用方 play / setaudio / close。
    fn mci_open(path: &Path, ext: &str) -> bool {
        let path_text = path.to_string_lossy();
        if !path.is_file() || path_text.contains('"') || path_text.chars().any(|c| c.is_control()) {
            return false;
        }
        let _ = mci(&format!("close {ALIAS}"));
        let dev = if ext == "mp3" { " type mpegvideo" } else { "" };
        let open = mci(&format!("open \"{path_text}\"{dev} alias {ALIAS}"));
        if open != 0 {
            crate::pipe::log(&format!(
                "sound mci open {} {}",
                mci_text(open),
                path.display()
            ));
            return false;
        }
        true
    }

    /// 带固定音量播放自定义音频（2.4）。两条路都在本机核实过：
    /// - MP3：MCI 的 setaudio volume（0–1000）被 mpegvideo 设备接受，打开后、
    ///   播放前下发即可；
    /// - WAV：waveaudio 设备实测不支持 setaudio（返回 261），改走软件衰减——
    ///   把 PCM 采样按音量缩放后用 PlaySound 的内存形态播放；缩不了的压缩
    ///   编码如实降级，按系统音量放完并在流水账记录，不假装调过。
    ///
    /// 满音量与「跟随 Windows」等价，直接走原播放路径。
    pub fn play_with_volume(path: &Path, percent: u8) -> Outcome {
        let percent = percent.clamp(1, 100);
        if percent >= 100 {
            return match play_file(path) {
                true if is_wav(path) => Outcome::Played, // PlaySound 异步，不占别名
                true => Outcome::Holding,
                false => Outcome::Failed,
            };
        }
        if is_wav(path) {
            return match scaled_wav_bytes(path, percent) {
                Some(bytes) => {
                    if play_wav_memory(&bytes) {
                        Outcome::Played
                    } else {
                        Outcome::Failed
                    }
                }
                None => {
                    // 压缩编码的 WAV（ADPCM 等）缩不了采样：如实降级为全音量。
                    crate::pipe::log(&format!(
                        "sound volume fallback loud path={}",
                        path.display()
                    ));
                    if play_file(path) {
                        Outcome::Played
                    } else {
                        Outcome::Failed
                    }
                }
            };
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if !mci_open(path, &ext) {
            return Outcome::Failed;
        }
        let vol = mci_volume(percent);
        let set = mci(&format!("setaudio {ALIAS} volume to {vol}"));
        if set != 0 {
            // 这台机器的解码设备不认音量命令：照常放完这一次，流水账如实记录。
            crate::pipe::log(&format!(
                "sound setaudio {} vol={vol} path={}",
                mci_text(set),
                path.display()
            ));
        }
        let play = mci(&format!("play {ALIAS}"));
        if play != 0 {
            crate::pipe::log(&format!(
                "sound mci play {} {}",
                mci_text(play),
                path.display()
            ));
            let _ = mci(&format!("close {ALIAS}"));
            return Outcome::Failed;
        }
        Outcome::Holding
    }

    /// 界面音量（1–100）映射到 MCI 的音量刻度（0–1000）。
    pub fn mci_volume(percent: u8) -> u32 {
        (percent.clamp(1, 100) as u32) * 10
    }

    /// 把 WAV 的 PCM 采样按音量（1–99）缩放，返回能直接交给 PlaySound 的内存
    /// WAV：头部与非采样块原样保留，只改 data 块里的采样值。只认无压缩的整型 /
    /// 浮点 PCM（提示音的实际主流）；压缩编码（ADPCM 等）返回 None，调用方如实
    /// 降级为全音量播放。
    pub fn scaled_wav_bytes(path: &Path, volume: u8) -> Option<Vec<u8>> {
        use std::io::Read;
        const MAX_WAV_BYTES: u64 = 10 * 1024 * 1024;
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() > MAX_WAV_BYTES {
            return None;
        }
        let mut raw = Vec::new();
        std::fs::File::open(path)
            .ok()?
            .take(MAX_WAV_BYTES + 1)
            .read_to_end(&mut raw)
            .ok()?;
        if raw.len() as u64 > MAX_WAV_BYTES
            || raw.len() < 12
            || &raw[0..4] != b"RIFF"
            || &raw[8..12] != b"WAVE"
        {
            return None;
        }
        // 校正 RIFF 外层长度字段，防止 PlaySoundW(SND_MEMORY) 信任异常头部而越界读取。
        let riff_size = (raw.len() - 8) as u32;
        raw[4..8].copy_from_slice(&riff_size.to_le_bytes());
        // 走一遍块目录：fmt 拿编码与采样位宽，data 拿采样区位置。
        let mut fmt: Option<(u16, u16)> = None; // (编码, 位宽)
        let mut data: Option<(usize, usize)> = None; // (起点, 长度)
        let mut offset = 12usize;
        while offset + 8 <= raw.len() {
            let id = &raw[offset..offset + 4];
            let size = u32::from_le_bytes([
                raw[offset + 4],
                raw[offset + 5],
                raw[offset + 6],
                raw[offset + 7],
            ]) as usize;
            let body = offset + 8;
            let end = body.checked_add(size)?;
            if end > raw.len() {
                return None; // 声明的长度越界：文件不完整，交给原有播放路径兜底
            }
            match id {
                b"fmt " => {
                    if size < 16 {
                        return None;
                    }
                    let mut codec = u16::from_le_bytes([raw[body], raw[body + 1]]);
                    let bits = u16::from_le_bytes([raw[body + 14], raw[body + 15]]);
                    // 扩展形态（0xFFFE）的真正编码写在子格式 GUID 的前 2 字节里。
                    if codec == 0xFFFE && size >= 26 {
                        codec = u16::from_le_bytes([raw[body + 24], raw[body + 25]]);
                    }
                    fmt = Some((codec, bits));
                }
                b"data" => data = Some((body, size)),
                _ => {}
            }
            // 块按 2 字节对齐：奇数长度的块后面有一个填充字节。
            offset = end.checked_add(size & 1)?;
        }
        let (codec, bits) = fmt?;
        let (start, len) = data?;
        if len == 0 {
            return None;
        }
        let factor = volume as i32;
        {
            let samples = &mut raw[start..start + len];
            match (codec, bits) {
                (1, 8) => {
                    // 8 位是无偏移的无符号采样，先搬到带符号中点再缩放。
                    for b in samples.iter_mut() {
                        let centered = (*b as i32 - 128) * factor / 100;
                        *b = (centered + 128).clamp(0, 255) as u8;
                    }
                }
                (1, 16) => {
                    for chunk in samples.as_chunks_mut::<2>().0 {
                        let s = i16::from_le_bytes(*chunk);
                        let scaled =
                            ((s as i32 * factor) / 100).clamp(i16::MIN as i32, i16::MAX as i32);
                        chunk.copy_from_slice(&(scaled as i16).to_le_bytes());
                    }
                }
                (1, 24) => {
                    for chunk in samples.as_chunks_mut::<3>().0 {
                        let raw24 = (chunk[0] as i32)
                            | ((chunk[1] as i32) << 8)
                            | ((chunk[2] as i32) << 16);
                        let s = if raw24 & 0x80_0000 != 0 {
                            raw24 - 0x100_0000
                        } else {
                            raw24
                        };
                        let scaled = (s * factor / 100).clamp(-(1 << 23), (1 << 23) - 1);
                        chunk[0] = (scaled & 0xFF) as u8;
                        chunk[1] = ((scaled >> 8) & 0xFF) as u8;
                        chunk[2] = ((scaled >> 16) & 0xFF) as u8;
                    }
                }
                (1, 32) => {
                    for chunk in samples.as_chunks_mut::<4>().0 {
                        let s = i32::from_le_bytes(*chunk);
                        let scaled = ((s as i64 * factor as i64) / 100)
                            .clamp(i32::MIN as i64, i32::MAX as i64)
                            as i32;
                        chunk.copy_from_slice(&scaled.to_le_bytes());
                    }
                }
                (3, 32) => {
                    for chunk in samples.as_chunks_mut::<4>().0 {
                        let s = f32::from_le_bytes(*chunk);
                        let scaled = s * (factor as f32 / 100.0);
                        chunk.copy_from_slice(&scaled.to_le_bytes());
                    }
                }
                _ => return None, // 压缩编码或罕见位宽：缩不了，交给降级路径
            }
        }
        Some(raw)
    }

    /// 播放内存里的 WAV（PlaySound 的 SND_MEMORY 形态）。同步放完：发声线程
    /// 本来就为语音朗读阻塞，提示音只有一两秒；换来的是缓冲区随函数返回即可
    /// 释放，不必为异步播放把整份采样一直留在内存里。
    fn play_wav_memory(bytes: &[u8]) -> bool {
        unsafe {
            PlaySoundW(
                PCWSTR(bytes.as_ptr() as *const u16),
                None,
                SND_MEMORY | SND_SYNC | SND_NODEFAULT,
            )
        }
        .as_bool()
    }

    pub fn mci(command: &str) -> u32 {
        let wide: Vec<u16> = command.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe { mciSendStringW(PCWSTR(wide.as_ptr()), None, None) }
    }

    /// 别名是否已经放完（或压根没打开）。开着却查不到状态也当作放完，
    /// 宁可早关一次，也不要一直占着文件。
    fn mci_finished() -> bool {
        match mci_query(&format!("status {ALIAS} mode")) {
            Some(mode) => !matches!(mode.as_str(), "playing" | "paused" | "seeking"),
            None => true,
        }
    }

    fn mci_query(command: &str) -> Option<String> {
        let wide: Vec<u16> = command.encode_utf16().chain(std::iter::once(0)).collect();
        let mut buf = [0u16; 64];
        let code = unsafe { mciSendStringW(PCWSTR(wide.as_ptr()), Some(&mut buf[..]), None) };
        if code != 0 {
            return None;
        }
        let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    fn mci_text(code: u32) -> String {
        let mut buf = [0u16; 256];
        unsafe {
            if mciGetErrorStringW(code, &mut buf).as_bool() {
                let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
                return String::from_utf16_lossy(&buf[..len]);
            }
        }
        format!("code={code}")
    }

    fn speak(voice: &ISpVoice, text: &str, interrupt: bool) {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let _ = voice.Speak(PCWSTR(wide.as_ptr()), speak_flags(interrupt), None);
        }
    }

    /// 打断式朗读的标志位组装（第 2 波 voice-queue-mode）：
    /// 始终带 SPF_IS_NOT_XML，防止不可信的标题/正文被 SAPI 5 当作 XML/SSML 解析（如超长静音或改音量）。
    pub fn speak_flags(interrupt: bool) -> u32 {
        if interrupt {
            (SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0 | SPF_IS_NOT_XML.0) as u32
        } else {
            (SPF_DEFAULT.0 | SPF_IS_NOT_XML.0) as u32
        }
    }

    /// 朗读接口里现在有没有话正在念（第 2 波打断式异步朗读的收摊判定）。
    /// 查询失败按「没在念」处理——宁可早一点接下一个任务，不卡住发声线程。
    fn voice_speaking(voice: &ISpVoice) -> bool {
        unsafe {
            let mut status: SPVOICESTATUS = std::mem::zeroed();
            let _ = voice.GetStatus(&mut status, std::ptr::null_mut());
            status.dwRunningState & (SPRS_IS_SPEAKING.0 as u32) != 0
        }
    }
}

/// macOS / Linux：调用系统自带的播放与朗读命令，装不上就算了（不报错）。
#[cfg(not(windows))]
mod imp {
    use super::{AudioJob, VoiceInfo};
    use agentbell_core::i18n::Lang;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    /// 本机人声枚举暂不支持：返回空列表（设置页隐藏该选项、导入校验不动原值）。
    pub fn list_supported_voices() -> Vec<VoiceInfo> {
        Vec::new()
    }

    pub fn run(rx: Receiver<AudioJob>) {
        while let Ok(job) = rx.recv() {
            match job {
                AudioJob::Sound {
                    level,
                    file,
                    volume,
                } => {
                    if !file
                        .as_deref()
                        .map(|p| play_file(p, volume))
                        .unwrap_or(false)
                    {
                        beep(level);
                    }
                }
                AudioJob::Alarm { level } => {
                    beep(level);
                    std::thread::sleep(Duration::from_millis(150));
                    beep(level);
                }
                AudioJob::Speak {
                    text,
                    volume,
                    rate,
                    lang,
                    ..
                } => speak(&text, volume, rate, lang),
            }
        }
    }

    fn spawn_quiet(program: &str, args: &[&str]) -> bool {
        let Ok(mut child) = Command::new(program)
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        // 回收子进程，避免长时间运行累积僵尸进程。
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        true
    }

    fn beep(level: u8) {
        #[cfg(target_os = "macos")]
        {
            let sound = match level {
                3 => "Basso",
                2 => "Sosumi",
                _ => "Ping",
            };
            let path = format!("/System/Library/Sounds/{sound}.aiff");
            spawn_quiet("afplay", &["--", &path]);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let event = match level {
                3 => "dialog-error",
                2 => "dialog-warning",
                _ => "complete",
            };
            spawn_quiet("canberra-gtk-play", &["-i", event]);
        }
    }

    fn play_file(path: &Path, volume: Option<u8>) -> bool {
        if !path.is_file() {
            return false;
        }
        let file = path.to_string_lossy().to_string();
        #[cfg(target_os = "macos")]
        {
            if let Some(vol) = super::unix_afplay_volume_arg(volume) {
                spawn_quiet("afplay", &["-v", &vol, "--", &file])
            } else {
                spawn_quiet("afplay", &["--", &file])
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = volume;
            if which_exists("paplay") {
                return spawn_quiet("paplay", &["--", &file]);
            }
            if which_exists("aplay") {
                return spawn_quiet("aplay", &["-q", "--", &file]);
            }
            if which_exists("ffplay") {
                return spawn_quiet(
                    "ffplay",
                    &["-nodisp", "-autoexit", "-loglevel", "quiet", "--", &file],
                );
            }
            false
        }
    }

    /// 按任务携带的语种、音量与语速调朗读命令：用 `--` 隔离参数，防止不可信文本被当作命令行选项。
    fn speak(text: &str, volume: u8, rate: i32, lang: Lang) {
        if volume == 0 {
            return;
        }
        let safe_text = super::sanitize_speech_text(text);
        if safe_text.is_empty() {
            return;
        }
        #[cfg(target_os = "macos")]
        {
            let _ = lang;
            let rate_arg = super::unix_macos_say_rate(rate).to_string();
            spawn_quiet("say", &["-r", &rate_arg, "--", &safe_text]);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let voice_code = super::unix_espeak_voice_code(lang);
            let (speed, amp) = super::unix_espeak_rate_and_amp(rate, volume);
            let speed_arg = speed.to_string();
            let amp_arg = amp.to_string();
            // 依次尝试常见朗读器；具体语音取决于系统是否安装。
            if which_exists("espeak-ng") {
                spawn_quiet(
                    "espeak-ng",
                    &[
                        "-v", voice_code, "-s", &speed_arg, "-a", &amp_arg, "--", &safe_text,
                    ],
                );
            } else if which_exists("spd-say") {
                let spd_rate = super::unix_spd_say_rate(rate).to_string();
                spawn_quiet("spd-say", &["-w", "-r", &spd_rate, "--", &safe_text]);
            } else if which_exists("espeak") {
                spawn_quiet(
                    "espeak",
                    &[
                        "-v", voice_code, "-s", &speed_arg, "-a", &amp_arg, "--", &safe_text,
                    ],
                );
            }
        }
    }

    fn which_exists(program: &str) -> bool {
        if let Ok(path) = std::env::var("PATH") {
            for dir in path.split(':') {
                let candidate = std::path::Path::new(dir).join(program);
                if candidate.is_file() {
                    return true;
                }
            }
        }
        false
    }
}

use imp::run;

/// 真的会出声的验证。默认跳过（`cargo test -- --ignored` 手动跑断言），
/// 免得日常跑测试时突然响一声。
#[cfg(all(test, windows))]
mod tests {
    use super::imp;
    use agentbell_core::i18n::Lang;

    #[test]
    #[ignore = "会真的出声，按需运行：cargo test -p agentbell-gui -- --ignored"]
    fn plays_wav_through_play_sound() {
        let path = std::path::Path::new(r"C:\Windows\Media\Alarm01.wav");
        if !path.is_file() {
            return; // 精简版系统没带媒体文件
        }
        assert!(imp::play_file(path), "PlaySound 没能播放 WAV");
    }

    #[test]
    #[ignore = "会真的出声，按需运行：cargo test -p agentbell-gui -- --ignored"]
    fn plays_mp3_through_mci() {
        let path =
            std::path::Path::new(r"C:\Windows\ImmersiveControlPanel\SystemSettings\Assets\Guy.mp3");
        if !path.is_file() {
            return;
        }
        let played = imp::play_file(path);
        // 别一直占着这个文件。
        let _ = imp::mci("close agentbell_alert");
        assert!(played, "MCI 没能播放 MP3");
    }

    /// 枚举本机五语人声：只验证「能跑完、条目字段与语种完整」，不验证装没装
    /// 人声（精简系统可能一个都没有）。不发声，常规测试可跑。
    #[test]
    fn voice_enumeration_runs() {
        let voices = imp::list_supported_voices();
        for voice in &voices {
            assert!(!voice.id.is_empty(), "人声标识不能为空");
            assert!(!voice.name.is_empty(), "人声展示名不能为空");
            assert!(
                [Lang::ZhCn, Lang::ZhTw, Lang::En, Lang::Ja, Lang::Es].contains(&voice.lang),
                "人声语种必须是五档之一：{:?}",
                voice.lang
            );
        }
    }

    // ---------------- 人声语种与跟随语言挑人声（第 4 波） ----------------

    /// 人声语言属性 → 五语：十六进制语言 ID 按简中/繁中白名单/英文/日语/西班牙语
    /// 归档，无 ID 的老写法按 zh / ja / es / en 字样与繁中标记兜底，其余语种不收。
    #[test]
    fn voice_lang_parses_registry_language_attribute() {
        use imp::voice_lang;
        // 十六进制语言 ID：简中（804）、繁中（404 / C04 / 1404 / 7C04）、英文（409 / 809）。
        assert_eq!(voice_lang("804;Chinese (Simplified)"), Some(Lang::ZhCn));
        assert_eq!(voice_lang("404;Chinese (Traditional)"), Some(Lang::ZhTw));
        assert_eq!(voice_lang("C04;Chinese (Hong Kong)"), Some(Lang::ZhTw));
        assert_eq!(voice_lang("1404"), Some(Lang::ZhTw));
        assert_eq!(voice_lang("7C04"), Some(Lang::ZhTw));
        assert_eq!(voice_lang("409;English (United States)"), Some(Lang::En));
        assert_eq!(voice_lang("809;English (United Kingdom)"), Some(Lang::En));
        // 日语（411）与西班牙语（C0A / 80A）各归各档。
        assert_eq!(voice_lang("411;Japanese"), Some(Lang::Ja));
        assert_eq!(voice_lang("C0A;Spanish (Spain)"), Some(Lang::Es));
        assert_eq!(voice_lang("80A;Spanish (Mexico)"), Some(Lang::Es));
        // 其余未支持的主语言（如法语 40C）不收。
        assert_eq!(voice_lang("40C;French"), None);
        // 解析不了 ID 的兜底写法：zh 字样带繁中标记归繁中，其余 zh 归简中，en 归英文；
        // 连 zh / en 字样都没有的（如纯 "Chinese" 字样）认不出，宁可漏收不错收。
        assert_eq!(voice_lang("zh-TW"), Some(Lang::ZhTw));
        assert_eq!(voice_lang("zh_HK"), Some(Lang::ZhTw));
        assert_eq!(voice_lang("zh-Hant"), Some(Lang::ZhTw));
        assert_eq!(voice_lang("zh-CN"), Some(Lang::ZhCn));
        assert_eq!(voice_lang("Chinese"), None);
        assert_eq!(voice_lang("English (United States)"), Some(Lang::En));
        assert_eq!(voice_lang("French"), None);
        assert_eq!(voice_lang(""), None);
        // 日语与西班牙语：语言 ID（411=ja-JP、C0A=es-ES、80A=es-MX）与语种名两种写法。
        assert_eq!(voice_lang("411"), Some(Lang::Ja));
        assert_eq!(voice_lang("C0A;Spanish (Spain)"), Some(Lang::Es));
        assert_eq!(voice_lang("80A;Spanish (Mexico)"), Some(Lang::Es));
        assert_eq!(voice_lang("Japanese"), Some(Lang::Ja));
        assert_eq!(voice_lang("Spanish (Spain)"), Some(Lang::Es));
        assert_eq!(voice_lang("ja-JP"), Some(Lang::Ja));
        assert_eq!(voice_lang("es-MX"), Some(Lang::Es));
        // 裸代码前缀不得单独判语种：Estonian（爱沙尼亚语）以 es 开头，
        // 不应被误当成西班牙语。
        assert_eq!(voice_lang("Estonian"), None);
    }

    /// 「系统默认（跟随语言）」挑人声优先级：简中优先简中人声、繁中优先
    /// 繁中人声（找不到退简中）、英文/日语/西班牙语各优先同语种人声；本机
    /// 一个匹配的都没有时回 None（交播放端回真正的系统默认人声）。
    #[test]
    fn pick_voice_for_lang_follows_language_priority() {
        use imp::pick_voice_for_lang;
        let zh_cn = ("id-zh-cn".to_string(), Lang::ZhCn);
        let zh_tw = ("id-zh-tw".to_string(), Lang::ZhTw);
        let en = ("id-en".to_string(), Lang::En);
        let ja = ("id-ja".to_string(), Lang::Ja);
        let es = ("id-es".to_string(), Lang::Es);
        let all = [
            zh_cn.clone(),
            zh_tw.clone(),
            en.clone(),
            ja.clone(),
            es.clone(),
        ];

        // 简中：优先简中人声。
        assert_eq!(
            pick_voice_for_lang(Lang::ZhCn, &all).as_deref(),
            Some("id-zh-cn")
        );
        // 繁中：优先繁中人声。
        assert_eq!(
            pick_voice_for_lang(Lang::ZhTw, &all).as_deref(),
            Some("id-zh-tw")
        );
        // 英文 / 日语 / 西班牙语：各优先同语种人声。
        assert_eq!(
            pick_voice_for_lang(Lang::En, &all).as_deref(),
            Some("id-en")
        );
        assert_eq!(
            pick_voice_for_lang(Lang::Ja, &all).as_deref(),
            Some("id-ja")
        );
        assert_eq!(
            pick_voice_for_lang(Lang::Es, &all).as_deref(),
            Some("id-es")
        );

        // 本机只有繁中人声：繁中档照常挑到；简中档退繁中（同是普通话，能出声）。
        let tw_only = [zh_tw.clone()];
        assert_eq!(
            pick_voice_for_lang(Lang::ZhTw, &tw_only).as_deref(),
            Some("id-zh-tw")
        );
        assert_eq!(
            pick_voice_for_lang(Lang::ZhCn, &tw_only).as_deref(),
            Some("id-zh-tw")
        );
        // 本机只有简中人声：繁中档退简中（拍板口径：找不到 zh-TW/zh-HK 退 zh-CN）。
        let cn_only = [zh_cn.clone()];
        assert_eq!(
            pick_voice_for_lang(Lang::ZhTw, &cn_only).as_deref(),
            Some("id-zh-cn")
        );
        assert_eq!(
            pick_voice_for_lang(Lang::ZhCn, &cn_only).as_deref(),
            Some("id-zh-cn")
        );

        // 本机一个中文/英文人声都没有：各档全部回 None（系统默认人声）。
        let empty: [(String, Lang); 0] = [];
        assert_eq!(pick_voice_for_lang(Lang::ZhCn, &empty), None);
        assert_eq!(pick_voice_for_lang(Lang::ZhTw, &empty), None);
        assert_eq!(pick_voice_for_lang(Lang::En, &empty), None);
        assert_eq!(pick_voice_for_lang(Lang::Ja, &empty), None);
        assert_eq!(pick_voice_for_lang(Lang::Es, &empty), None);
        let english_only = [en.clone()];
        assert_eq!(pick_voice_for_lang(Lang::ZhCn, &english_only), None);
        assert_eq!(
            pick_voice_for_lang(Lang::En, &english_only).as_deref(),
            Some("id-en")
        );
        // 日语/西班牙语不跨语种退让：别的语种人声念日语/西语基本无声，
        // 宁可回系统默认人声。
        let no_ja_es = [zh_cn.clone(), en.clone()];
        assert_eq!(pick_voice_for_lang(Lang::Ja, &no_ja_es), None);
        assert_eq!(pick_voice_for_lang(Lang::Es, &no_ja_es), None);
    }

    // ---------------- 提示音音量（2.4） ----------------

    /// 造一个最小的 16 位 PCM WAV：44 字节规范头 + 采样。
    fn mini_wav(samples: &[i16]) -> Vec<u8> {
        let data_bytes = samples.len() * 2;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&((36 + data_bytes) as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // 无压缩 PCM
        wav.extend_from_slice(&1u16.to_le_bytes()); // 单声道
        wav.extend_from_slice(&44100u32.to_le_bytes());
        wav.extend_from_slice(&88200u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes()); // 块对齐
        wav.extend_from_slice(&16u16.to_le_bytes()); // 位宽
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(data_bytes as u32).to_le_bytes());
        for s in samples {
            wav.extend_from_slice(&s.to_le_bytes());
        }
        wav
    }

    #[test]
    fn percent_maps_to_mci_volume_scale() {
        assert_eq!(imp::mci_volume(1), 10, "刻度下限 1 → 10");
        assert_eq!(
            imp::mci_volume(50),
            500,
            "线性映射：界面 1–100 → MCI 0–1000"
        );
        assert_eq!(imp::mci_volume(100), 1000, "刻度上限 100 → 1000");
        assert_eq!(imp::mci_volume(0), 10, "越界值钳回下限");
        assert_eq!(imp::mci_volume(255), 1000, "越界值钳回上限");
    }

    // ---------------- 打断式朗读的标志位（第 2 波） ----------------

    /// 普通语音仅带 SPF_IS_NOT_XML（防止提醒文本被当作 XML/SSML 解析）；
    /// 打断式语音在此基础上叠加「异步发起（SPF_ASYNC）+ 念前清队（SPF_PURGEBEFORESPEAK）」——
    /// 打断正在念的前一句，同时让发声线程不再被这一句堵住。
    #[test]
    fn speak_flags_enable_async_purge_only_for_interrupt() {
        use windows::Win32::Media::Speech::{SPF_ASYNC, SPF_IS_NOT_XML, SPF_PURGEBEFORESPEAK};
        assert_eq!(
            imp::speak_flags(false),
            SPF_IS_NOT_XML.0 as u32,
            "普通语音带 SPF_IS_NOT_XML 防 SSML 注入"
        );
        assert_eq!(
            imp::speak_flags(true),
            (SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0 | SPF_IS_NOT_XML.0) as u32,
            "打断式＝异步 + 念前清队 + SPF_IS_NOT_XML"
        );
    }

    #[test]
    fn scales_pcm_wav_samples_and_keeps_header() {
        let dir = std::env::temp_dir().join(format!(
            "agentbell-sound-scale-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ding.wav");
        std::fs::write(&path, mini_wav(&[16000, -16000, 100, -100])).unwrap();

        let scaled = imp::scaled_wav_bytes(&path, 50).expect("PCM WAV 应能缩放");
        // 采样减半，头部与非采样区原样保留。
        assert_eq!(scaled, mini_wav(&[8000, -8000, 50, -50]));

        let _ = std::fs::remove_dir_all(dir);
    }

    /// 压缩编码的 WAV（a-law）缩不了采样：如实返回 None，让调用方降级为全音量。
    #[test]
    fn skips_compressed_wav() {
        let dir = std::env::temp_dir().join(format!(
            "agentbell-sound-compressed-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ding.wav");
        let mut wav = mini_wav(&[1000]);
        wav[20] = 6; // fmt 块里的编码字段：6 = a-law 压缩
        std::fs::write(&path, &wav).unwrap();

        assert!(imp::scaled_wav_bytes(&path, 50).is_none());

        let _ = std::fs::remove_dir_all(dir);
    }

    /// 真会出声：两条音量路线各放一遍。WAV 走采样缩放（软件衰减），
    /// MP3 走 MCI 的 setaudio volume（本机实测 mpegvideo 设备接受）。
    #[test]
    #[ignore = "会真的出声，按需运行：cargo test -p agentbell-gui -- --ignored"]
    fn volume_paths_play_wav_and_mp3() {
        let wav = std::path::Path::new(r"C:\Windows\Media\Alarm01.wav");
        if wav.is_file() {
            assert!(
                matches!(imp::play_with_volume(wav, 30), imp::Outcome::Played),
                "缩放后的 WAV 应能播放"
            );
        }
        let mp3 =
            std::path::Path::new(r"C:\Windows\ImmersiveControlPanel\SystemSettings\Assets\Guy.mp3");
        if mp3.is_file() {
            let outcome = imp::play_with_volume(mp3, 30);
            // 别一直占着这个文件。
            let _ = imp::mci("close agentbell_alert");
            assert!(
                matches!(outcome, imp::Outcome::Holding),
                "MP3 应经 MCI 带音量播放"
            );
        }
    }
}

#[cfg(test)]
mod cross_platform_tests {
    use super::*;

    #[test]
    fn sanitize_and_unix_audio_param_mappings_work() {
        assert_eq!(sanitize_speech_text("  hi\x00\nworld\t!  "), "hiworld!");
        assert_eq!(sanitize_speech_text(&"a".repeat(600)).chars().count(), 500);

        assert_eq!(unix_afplay_volume_arg(None), None);
        assert_eq!(unix_afplay_volume_arg(Some(100)), None);
        assert_eq!(unix_afplay_volume_arg(Some(50)).as_deref(), Some("0.50"));
        assert_eq!(unix_afplay_volume_arg(Some(0)).as_deref(), Some("0.01"));

        assert_eq!(unix_macos_say_rate(0), 170);
        assert_eq!(unix_macos_say_rate(-20), 90);
        assert_eq!(unix_macos_say_rate(20), 250);

        assert_eq!(unix_espeak_rate_and_amp(0, 80), (160, 160));
        assert_eq!(unix_espeak_rate_and_amp(-20, 0), (80, 2));
        assert_eq!(unix_espeak_rate_and_amp(20, 150), (240, 200));

        assert_eq!(unix_spd_say_rate(-2), -20);
        assert_eq!(unix_spd_say_rate(99), 100);

        assert_eq!(unix_espeak_voice_code(Lang::En), "en");
        assert_eq!(unix_espeak_voice_code(Lang::Ja), "ja");
        assert_eq!(unix_espeak_voice_code(Lang::Es), "es");
        assert_eq!(unix_espeak_voice_code(Lang::ZhCn), "zh");
        assert_eq!(unix_espeak_voice_code(Lang::ZhTw), "zh");
    }
}
