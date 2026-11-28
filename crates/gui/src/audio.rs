use std::path::PathBuf;
use std::sync::mpsc::Receiver;

/// 本机朗读人声的信息：`id` 是写入设置的标识，`name` 是下拉框展示的人名。
#[derive(Debug, Clone, serde::Serialize)]
pub struct VoiceInfo {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone)]
pub enum AudioJob {
    /// 提示音。`file` 为自定义音频，None 表示系统默认提示音；`level` 决定默认音的轻重。
    Sound { level: u8, file: Option<PathBuf> },
    /// 急促的双响（连响报警用）：两声系统提示音，间隔约 0.15 秒。
    Alarm { level: u8 },
    /// volume 为 0–100 的语音音量；`voice` 为本机嗓音标识（None = 系统默认人声），
    /// `rate` 为 Windows 朗读接口的语速（-10 最慢到 10 最快）。非 Windows 平台暂不使用。
    Speak {
        text: String,
        volume: u8,
        voice: Option<String>,
        rate: i32,
    },
}

pub fn spawn(rx: Receiver<AudioJob>) {
    std::thread::Builder::new()
        .name("agentbell-audio".into())
        .spawn(move || run(rx))
        .ok();
}

/// 本机已装的中文朗读人声（供设置页「嗓音」下拉使用）。
/// 枚举走 Windows 自带的语音接口；失败返回空列表，界面据此隐藏该选项。
pub fn list_chinese_voices() -> Vec<VoiceInfo> {
    imp::list_chinese_voices()
}

#[cfg(windows)]
mod imp {
    use super::{AudioJob, VoiceInfo};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::sync::mpsc::{Receiver, RecvTimeoutError};
    use std::time::Duration;
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FILENAME, SND_NODEFAULT};
    use windows::Win32::Media::Multimedia::{mciGetErrorStringW, mciSendStringW};
    use windows::Win32::Media::Speech::{
        ISpDataKey, ISpObjectToken, ISpObjectTokenCategory, ISpVoice, SpObjectTokenCategory,
        SpVoice,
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
    /// Windows 语音接口里「朗读人声」这一类的注册表位置（SAPI5 约定）。
    const SPCAT_VOICES: &str = "HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Speech\\Voices";

    pub fn run(rx: Receiver<AudioJob>) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }

        let voice: Option<ISpVoice> = unsafe { CoCreateInstance(&SpVoice, None, CLSCTX_ALL).ok() };
        // 当前嗓音对应的标识：任务要求和上次不同（或回默认）时才重新解析，
        // 换一次嗓音只查一次本机列表，不逐句去翻。
        let mut loaded_voice: Option<String> = None;

        // MCI 播放期间会占着音频文件。放完就关掉别名，否则用户换一个同名音频时
        // 会撞上「文件正被占用」，我们自己的副本也删不掉。
        let mut holding = false;
        loop {
            let job = if holding {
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
                Some(AudioJob::Sound { level, file }) => {
                    holding = play_sound(level, file.as_deref());
                }
                Some(AudioJob::Alarm { level }) => {
                    play_double_beep(level);
                }
                Some(AudioJob::Speak {
                    text,
                    volume,
                    voice: wanted,
                    rate,
                }) => {
                    if let Some(sp) = &voice {
                        unsafe {
                            let _ = sp.SetVolume(volume.clamp(1, 100) as u16);
                            // 语速按任务携带的设置执行，不再写死。
                            let _ = sp.SetRate(rate);
                        }
                        // 嗓音按任务携带的标识执行；找不到（或没指定）就回系统默认人声。
                        if loaded_voice.as_deref() != wanted.as_deref() {
                            let token = resolve_voice_token(wanted.as_deref());
                            unsafe {
                                let _ = sp.SetVoice(token.as_ref());
                            }
                            loaded_voice = wanted.clone();
                        }
                        speak(sp, &text);
                    }
                }
                None => {}
            }

            if holding && mci_finished() {
                let _ = mci(&format!("close {ALIAS}"));
                holding = false;
            }
        }

        // 退出时放开自定义音频的文件句柄。
        let _ = mci(&format!("close {ALIAS}"));

        unsafe {
            CoUninitialize();
        }
    }

    /// 按任务携带的嗓音标识解析出人声对象；没指定或找不到时返回 None（系统默认人声）。
    fn resolve_voice_token(id: Option<&str>) -> Option<ISpObjectToken> {
        let Some(id) = id else {
            return None;
        };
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
            let raw = unsafe { token.GetId() }.ok()?;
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

    /// 本机已装的中文朗读人声，供设置页下拉使用。
    /// 枚举涉及 COM，必须 STA 套间：照选文件框的做法单开一个线程，
    /// 2 秒内拿不到结果就当空列表，别把设置页卡住。
    pub fn list_chinese_voices() -> Vec<VoiceInfo> {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("agentbell-list-voices".into())
            .spawn(move || {
                let _ = tx.send(enumerate_chinese_voices());
            })
            .is_ok();
        if !spawned {
            return Vec::new();
        }
        rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default()
    }

    /// 枚举本机全部朗读人声，筛出中文的（语言主标识为 04）。
    fn enumerate_chinese_voices() -> Vec<VoiceInfo> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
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
                unsafe { tokens.Next(1, &mut token, Some(&mut fetched)) }.ok()?;
                if fetched == 0 {
                    break;
                }
                let token = token?;

                // 展示名优先用 Attributes\Name（如「Microsoft Huihui Desktop」），
                // 其次用注册表默认值，最后退回标识本身，保证下拉框总有字可显示。
                let attrs = unsafe { token.OpenKey(w!("Attributes")) }.ok();
                let name = attrs
                    .as_ref()
                    .and_then(|k| unsafe { read_string(k, w!("Name")) })
                    .or_else(|| unsafe { read_string(&token, PCWSTR::null()) })
                    .unwrap_or_default();

                // 语言属性形如 "804;Chinese (Simplified) (People's Republic of China)"：
                // 分号前是十六进制语言 ID，低 8 位为 0x04 即中文。
                let language = attrs
                    .as_ref()
                    .and_then(|k| unsafe { read_string(k, w!("Language")) })
                    .unwrap_or_default();
                if !is_chinese_language(&language) {
                    continue;
                }

                let raw_id = unsafe { token.GetId() }.ok()?;
                let id = unsafe { raw_id.to_string() }.unwrap_or_default();
                unsafe { CoTaskMemFree(Some(raw_id.0 as *mut core::ffi::c_void)) };
                out.push(VoiceInfo { id, name });
            }
            Some(out)
        })();
        unsafe {
            CoUninitialize();
        }
        out.unwrap_or_default()
    }

    /// 读出语音注册表里的一项字符串值，并释放系统分配的缓冲。
    unsafe fn read_string(key: &ISpDataKey, name: PCWSTR) -> Option<String> {
        let raw = unsafe { key.GetStringValue(name) }.ok()?;
        let text = unsafe { raw.to_string() }.unwrap_or_default();
        unsafe { CoTaskMemFree(Some(raw.0 as *mut core::ffi::c_void)) };
        Some(text)
    }

    /// 语言属性按十六进制语言 ID 判中文（主语言低 8 位 0x04：804 简体、404 繁体、
    /// C04 香港）；解析不了再看有没有 zh 字样。
    fn is_chinese_language(value: &str) -> bool {
        let first = value.split([';', ',']).next().unwrap_or("").trim();
        if let Ok(lang) = u32::from_str_radix(first, 16) {
            return lang & 0xff == 0x04;
        }
        value.to_ascii_lowercase().contains("zh")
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
    fn play_sound(level: u8, file: Option<&Path>) -> bool {
        if let Some(path) = file {
            if play_file(path) {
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
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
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
        let _ = mci(&format!("close {ALIAS}"));
        let dev = if ext == "mp3" {
            " type mpegvideo"
        } else {
            ""
        };
        let open = mci(&format!("open \"{}\"{dev} alias {ALIAS}", path.display()));
        if open != 0 {
            crate::pipe::log(&format!(
                "sound mci open {} {}",
                mci_text(open),
                path.display()
            ));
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

    fn speak(voice: &ISpVoice, text: &str) {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let _ = voice.Speak(PCWSTR(wide.as_ptr()), 0, Some(std::ptr::null_mut()));
        }
    }
}

/// macOS / Linux：调用系统自带的播放与朗读命令，装不上就算了（不报错）。
#[cfg(not(windows))]
mod imp {
    use super::{AudioJob, VoiceInfo};
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    pub fn list_chinese_voices() -> Vec<VoiceInfo> {
        Vec::new()
    }

    pub fn run(rx: Receiver<AudioJob>) {
        while let Ok(job) = rx.recv() {
            match job {
                AudioJob::Sound { level, file } => {
                    if !file.as_deref().map(play_file).unwrap_or(false) {
                        beep(level);
                    }
                }
                AudioJob::Alarm { level } => {
                    beep(level);
                    std::thread::sleep(Duration::from_millis(150));
                    beep(level);
                }
                AudioJob::Speak { text, .. } => speak(&text),
            }
        }
    }

    fn spawn_quiet(program: &str, args: &[&str]) -> bool {
        Command::new(program)
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }

    fn beep(level: u8) {
        #[cfg(target_os = "macos")]
        {
            let sound = match level {
                3 => "Basso",
                2 => "Sosumi",
                _ => "Ping",
            };
            spawn_quiet(
                "afplay",
                &[format!("/System/Library/Sounds/{sound}.aiff")],
            );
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

    fn play_file(path: &Path) -> bool {
        if !path.is_file() {
            return false;
        }
        let file = path.to_string_lossy().to_string();
        #[cfg(target_os = "macos")]
        {
            spawn_quiet("afplay", &[&file])
        }
        #[cfg(not(target_os = "macos"))]
        {
            if which_exists("paplay") {
                return spawn_quiet("paplay", &[&file]);
            }
            if which_exists("aplay") {
                return spawn_quiet("aplay", &["-q", &file]);
            }
            if which_exists("ffplay") {
                return spawn_quiet("ffplay", &["-nodisp", "-autoexit", "-loglevel", "quiet", &file]);
            }
            false
        }
    }

    fn speak(text: &str) {
        #[cfg(target_os = "macos")]
        {
            spawn_quiet("say", &["-r", "160", text]);
        }
        #[cfg(not(target_os = "macos"))]
        {
            // 依次尝试常见朗读器；中文语音取决于系统是否安装。
            if which_exists("espeak-ng") {
                spawn_quiet("espeak-ng", &["-v", "zh", "-s", "150", text]);
            } else if which_exists("spd-say") {
                spawn_quiet("spd-say", &["-w", "-r", "-20", text]);
            } else if which_exists("espeak") {
                spawn_quiet("espeak", &["-v", "zh", "-s", "150", text]);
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
        let path = std::path::Path::new(
            r"C:\Windows\ImmersiveControlPanel\SystemSettings\Assets\Guy.mp3",
        );
        if !path.is_file() {
            return;
        }
        let played = imp::play_file(path);
        // 别一直占着这个文件。
        let _ = imp::mci("close agentbell_alert");
        assert!(played, "MCI 没能播放 MP3");
    }

    /// 枚举本机中文人声：只验证「能跑完、条目字段完整」，不验证装没装人声
    /// （精简系统可能一个都没有）。不发声，常规测试可跑。
    #[test]
    fn voice_enumeration_runs() {
        let voices = imp::list_chinese_voices();
        for voice in &voices {
            assert!(!voice.id.is_empty(), "人声标识不能为空");
            assert!(!voice.name.is_empty(), "人声展示名不能为空");
        }
    }
}
