use std::sync::mpsc::Receiver;

#[derive(Debug, Clone)]
pub enum AudioJob {
    Beep(u8),
    Speak(String),
}

pub fn spawn(rx: Receiver<AudioJob>) {
    std::thread::Builder::new()
        .name("agentbell-audio".into())
        .spawn(move || run(rx))
        .ok();
}

#[cfg(windows)]
mod imp {
    use super::AudioJob;
    use std::sync::mpsc::Receiver;
    use windows::core::PCWSTR;
    use windows::Win32::Media::Speech::{ISpVoice, SpVoice};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::System::Diagnostics::Debug::MessageBeep;
    use windows::Win32::UI::WindowsAndMessaging::{
        MB_ICONASTERISK, MB_ICONEXCLAMATION, MB_ICONHAND, MESSAGEBOX_STYLE,
    };

    pub fn run(rx: Receiver<AudioJob>) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }

        let voice: Option<ISpVoice> = unsafe { CoCreateInstance(&SpVoice, None, CLSCTX_ALL).ok() };
        if let Some(voice) = &voice {
            unsafe {
                let _ = voice.SetVolume(80);
                let _ = voice.SetRate(-1);
            }
        }

        while let Ok(job) = rx.recv() {
            match job {
                AudioJob::Beep(level) => unsafe {
                    let _ = MessageBeep(beep_type(level));
                },
                AudioJob::Speak(text) => {
                    if let Some(voice) = &voice {
                        speak(voice, &text);
                    }
                }
            }
        }

        unsafe {
            CoUninitialize();
        }
    }

    fn beep_type(level: u8) -> MESSAGEBOX_STYLE {
        match level {
            2 => MB_ICONEXCLAMATION,
            3 => MB_ICONHAND,
            _ => MB_ICONASTERISK,
        }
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
    use super::AudioJob;
    use std::process::{Command, Stdio};
    use std::sync::mpsc::Receiver;

    pub fn run(rx: Receiver<AudioJob>) {
        while let Ok(job) = rx.recv() {
            match job {
                AudioJob::Beep(level) => beep(level),
                AudioJob::Speak(text) => speak(&text),
            }
        }
    }

    fn spawn_quiet(program: &str, args: &[&str]) {
        let _ = Command::new(program)
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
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
