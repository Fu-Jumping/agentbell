//! 自定义提示音：选一个音频文件，复制进数据目录，设置里只记这份副本。
//!
//! 复制而不是直接引用原路径，用户挪走或删掉源文件后提醒不会突然变成哑巴；
//! 副本保持原来的文件名，设置页直接显示，用户能认出自己选的是哪一个。

use agentbell_core::i18n::{t, t1, Key, Lang};
use std::path::{Path, PathBuf};

/// 播放链路只保证这两种最稳：WAV 走 PlaySound，MP3 走 MCI。
const ALLOWED: [&str; 2] = ["wav", "mp3"];
/// 提示音通常只有几秒，10 MB 已经很宽松；再大基本是选错文件了。
const MAX_BYTES: u64 = 10 * 1024 * 1024;

pub fn sounds_dir() -> PathBuf {
    agentbell_core::paths::data_dir().join("sounds")
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// 只做检查、不搬文件：扩展名与大小在这里挡掉，错误信息直接给用户看
/// （报错按当前语言出，第 2 波三语；简中与改动前逐字一致）。
pub fn validate(path: &Path, lang: Lang) -> Result<(), String> {
    if !ALLOWED.contains(&extension(path).as_str()) {
        return Err(t(Key::SndOnlyWavMp3, lang).to_string());
    }
    let meta = std::fs::metadata(path)
        .map_err(|_| t(Key::SndCannotRead, lang).to_string())?;
    if !meta.is_file() {
        return Err(t(Key::SndNotFile, lang).to_string());
    }
    if meta.len() == 0 {
        return Err(t(Key::SndEmptyFile, lang).to_string());
    }
    if meta.len() > MAX_BYTES {
        let mb = format!("{:.1}", meta.len() as f64 / 1_048_576.0);
        return Err(t1(Key::SndTooLarge, lang, &mb));
    }
    // WAV 头一眼就能验：扩展名对、内容却是别的东西（改后缀、下载不全）时直接挡掉。
    if extension(path) == "wav" && !looks_like_wav(path) {
        return Err(t(Key::SndWavBroken, lang).to_string());
    }
    Ok(())
}

fn looks_like_wav(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 12];
    match std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)) {
        Ok(()) => &head[0..4] == b"RIFF" && &head[8..12] == b"WAVE",
        Err(_) => false,
    }
}

pub fn store(src: &Path, lang: Lang) -> Result<PathBuf, String> {
    store_into(src, &sounds_dir(), lang)
}

/// 复制到 `dir`，并清掉该目录里旧的提示音，换几次也不会堆一堆文件。
fn store_into(src: &Path, dir: &Path, lang: Lang) -> Result<PathBuf, String> {
    validate(src, lang)?;
    std::fs::create_dir_all(dir)
        .map_err(|e| t1(Key::SndMkdirFailed, lang, &e.to_string()))?;
    let name = src
        .file_name()
        .ok_or_else(|| t(Key::SndBadName, lang).to_string())?;
    let target = dir.join(name);
    // 重复选同一个（副本已在目标位置）时不必复制，否则会把自己截断成空文件。
    if !same_file(src, &target) {
        std::fs::copy(src, &target)
            .map_err(|e| t1(Key::SndCopyFailed, lang, &e.to_string()))?;
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path != target && path.is_file() {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    Ok(target)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// 弹出系统文件选择框（标题、筛选器与报错按当前语言，第 2 波三语）；
/// 用户取消返回 Ok(None)。
#[cfg(windows)]
pub fn pick(lang: Lang) -> Result<Option<PathBuf>, String> {
    // IFileOpenDialog 要求 STA 套间。单开一个线程最省事：
    // 既满足套间要求，也不会碰到 Tauri 线程已经初始化过的 MTA。
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("agentbell-pick-sound".into())
        .spawn(move || {
            let _ = tx.send(show_dialog(lang));
        })
        .map_err(|e| t1(Key::DlgPickFailed, lang, &e.to_string()))?;
    rx.recv()
        .map_err(|e| t1(Key::DlgPickCrashed, lang, &e.to_string()))?
}

/// 创建并配好打开对话框（过滤器、标题、必须是真实文件；文案按当前语言）。
/// 单独拆出来是为了能测：CLSID、接口、选项这些最容易写错的部分不用真人点开也能验证。
#[cfg(windows)]
fn build_dialog(lang: Lang) -> Result<windows::Win32::UI::Shell::IFileOpenDialog, String> {
    use windows::core::w;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
    };

    let dialog: IFileOpenDialog = unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }
        .map_err(|e| t1(Key::DlgPickFailed, lang, &e.to_string()))?;

    // 筛选名按语言现场翻译（HSTRING 交给本函数作用域持有）；
    // 音频通配同时放行 WAV 与 MP3。
    let filter_name = windows::core::HSTRING::from(t(Key::FilterAudio, lang));
    let filters = [COMDLG_FILTERSPEC {
        pszName: windows::core::PCWSTR(filter_name.as_ptr()),
        pszSpec: w!("*.wav;*.mp3"),
    }];
    let title = windows::core::HSTRING::from(t(Key::DlgTitlePickSound, lang));
    let ok_label = windows::core::HSTRING::from(t(Key::DlgOkUseSound, lang));
    unsafe {
        let _ = dialog.SetFileTypes(&filters);
        if let Ok(options) = dialog.GetOptions() {
            let _ = dialog.SetOptions(
                options | FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST | FOS_FORCEFILESYSTEM,
            );
        }
        let _ = dialog.SetTitle(&title);
        let _ = dialog.SetOkButtonLabel(&ok_label);
    }
    Ok(dialog)
}

#[cfg(windows)]
fn show_dialog(lang: Lang) -> Result<Option<PathBuf>, String> {
    use windows::Win32::System::Com::{
        CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::SIGDN_FILESYSPATH;

    // 用户点「取消」时 Show 返回 0x800704C7（HRESULT_FROM_WIN32(ERROR_CANCELLED)），不是故障。
    const CANCELLED: i32 = 0x8007_04C7u32 as i32;

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| -> Result<Option<PathBuf>, String> {
            let dialog = build_dialog(lang)?;

            if let Err(err) = dialog.Show(None) {
                if err.code().0 == CANCELLED {
                    return Ok(None);
                }
                return Err(t1(Key::DlgPickShowError, lang, &err.to_string()));
            }

            let item = dialog
                .GetResult()
                .map_err(|e| t1(Key::DlgGetFileFailed, lang, &e.to_string()))?;
            let raw = item
                .GetDisplayName(SIGDN_FILESYSPATH)
                .map_err(|e| t1(Key::DlgGetPathFailed, lang, &e.to_string()))?;
            let path = raw
                .to_string()
                .map_err(|_| t(Key::DlgPathNotUnicode, lang).to_string());
            // GetDisplayName 分配的内存归调用方释放。
            CoTaskMemFree(Some(raw.0 as *const core::ffi::c_void));
            Ok(Some(PathBuf::from(path?)))
        })();
        CoUninitialize();
        result
    }
}

#[cfg(not(windows))]
pub fn pick(lang: Lang) -> Result<Option<PathBuf>, String> {
    Err(t(Key::SndPickUnsupported, lang).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "agentbell-sound-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn accepts_wav_and_mp3_case_insensitively() {
        let dir = temp_dir("accept");
        let wav = write_file(&dir, "ding.WAV", b"RIFF\x24\x00\x00\x00WAVEfmt ");
        let mp3 = write_file(&dir, "ding.mp3", b"ID3....");
        assert!(validate(&wav, Lang::ZhCn).is_ok());
        assert!(validate(&mp3, Lang::ZhCn).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 扩展名是 .wav 但内容不是：改后缀、下载中断都会长这样，得挡在入库之前。
    #[test]
    fn rejects_fake_wav() {
        let dir = temp_dir("fake");
        let fake = write_file(&dir, "fake.wav", b"this is not a wav file at all");
        let err = validate(&fake, Lang::ZhCn).unwrap_err();
        assert!(err.contains("损坏"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_other_extensions() {
        let dir = temp_dir("reject");
        let txt = write_file(&dir, "notes.txt", b"hello");
        let err = validate(&txt, Lang::ZhCn).unwrap_err();
        assert!(err.contains("WAV"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_empty_and_missing_files() {
        let dir = temp_dir("empty");
        let empty = write_file(&dir, "empty.wav", b"");
        assert!(validate(&empty, Lang::ZhCn).is_err());
        assert!(validate(&dir.join("missing.wav"), Lang::ZhCn).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 音频校验报错三语（第 2 波）：简中保留原句，繁中英文各自完整成句。
    #[test]
    fn validation_errors_have_three_language_variant() {
        let dir = temp_dir("langs");
        let fake = write_file(&dir, "fake.wav", b"not a wav");
        let want = [
            (Lang::ZhCn, "已损坏"),
            (Lang::ZhTw, "已損壞"),
            (Lang::En, "corrupted"),
        ];
        for (lang, word) in want {
            let err = validate(&fake, lang).unwrap_err();
            assert!(err.contains(word), "{lang:?}: {err}");
        }
        let txt = write_file(&dir, "notes.txt", b"hello");
        for (lang, word) in [
            (Lang::ZhCn, "只支持 WAV 或 MP3 音频"),
            (Lang::ZhTw, "只支援 WAV 或 MP3 音訊"),
            (Lang::En, "Only WAV or MP3 audio is supported"),
        ] {
            let err = validate(&txt, lang).unwrap_err();
            assert_eq!(err, word, "{lang:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_copies_into_target_and_cleans_old_ones() {
        let src_dir = temp_dir("src");
        let dst_dir = temp_dir("dst");
        // 目录里先放一个上一版提示音，换新之后应该被清掉。
        write_file(&dst_dir, "old.wav", b"old");

        let src = write_file(&src_dir, "ding.mp3", b"ID3-new");
        let stored = store_into(&src, &dst_dir, Lang::ZhCn).unwrap();

        assert_eq!(stored.file_name().unwrap(), "ding.mp3");
        assert_eq!(std::fs::read(&stored).unwrap(), b"ID3-new");
        assert!(!dst_dir.join("old.wav").exists(), "旧提示音应被清理");

        // 再喂一次同一个副本：不能把自己复制成空文件。
        let again = store_into(&stored, &dst_dir, Lang::ZhCn).unwrap();
        assert_eq!(std::fs::read(&again).unwrap(), b"ID3-new");

        let _ = std::fs::remove_dir_all(&src_dir);
        let _ = std::fs::remove_dir_all(&dst_dir);
    }

    /// 只创建、不 Show：验证 CLSID、接口与选项这些最容易写错的部分，
    /// 不用真人点开对话框也能发现「打不开文件框」这类问题。
    #[cfg(windows)]
    #[test]
    fn open_dialog_can_be_built() {
        use windows::Win32::System::Com::{
            CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
        };
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let built = build_dialog(Lang::ZhCn);
        let problem = built.as_ref().err().map(|e| e.to_string());
        // 先释放 COM 对象再退出套间，顺序反过来会在 Release 时踩空。
        drop(built);
        unsafe {
            CoUninitialize();
        }
        assert!(problem.is_none(), "{}", problem.unwrap_or_default());
    }
}
