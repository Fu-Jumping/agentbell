//! 自定义提示音：选一个音频文件，复制进数据目录，设置里只记这份副本。
//!
//! 复制而不是直接引用原路径，用户挪走或删掉源文件后提醒不会突然变成哑巴；
//! 副本保持原来的文件名，设置页直接显示，用户能认出自己选的是哪一个。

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

/// 只做检查、不搬文件：扩展名与大小在这里挡掉，错误信息直接给用户看。
pub fn validate(path: &Path) -> Result<(), String> {
    if !ALLOWED.contains(&extension(path).as_str()) {
        return Err("只支持 WAV 或 MP3 音频".into());
    }
    let meta = std::fs::metadata(path).map_err(|_| "读不到这个文件".to_string())?;
    if !meta.is_file() {
        return Err("这不是一个文件".into());
    }
    if meta.len() == 0 {
        return Err("这个文件是空的".into());
    }
    if meta.len() > MAX_BYTES {
        return Err(format!(
            "文件超过 10 MB（{:.1} MB），换一段短一点的音效吧",
            meta.len() as f64 / 1_048_576.0
        ));
    }
    // WAV 头一眼就能验：扩展名对、内容却是别的东西（改后缀、下载不全）时直接挡掉。
    if extension(path) == "wav" && !looks_like_wav(path) {
        return Err("这个 WAV 文件内容不完整或已损坏".into());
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

pub fn store(src: &Path) -> Result<PathBuf, String> {
    store_into(src, &sounds_dir())
}

/// 复制到 `dir`，并清掉该目录里旧的提示音，换几次也不会堆一堆文件。
fn store_into(src: &Path, dir: &Path) -> Result<PathBuf, String> {
    validate(src)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("创建目录失败：{e}"))?;
    let name = src.file_name().ok_or_else(|| "文件名不可用".to_string())?;
    let target = dir.join(name);
    // 重复选同一个（副本已在目标位置）时不必复制，否则会把自己截断成空文件。
    if !same_file(src, &target) {
        std::fs::copy(src, &target).map_err(|e| format!("复制音频失败：{e}"))?;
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

/// 弹出系统文件选择框；用户取消返回 Ok(None)。
#[cfg(windows)]
pub fn pick() -> Result<Option<PathBuf>, String> {
    // IFileOpenDialog 要求 STA 套间。单开一个线程最省事：
    // 既满足套间要求，也不会碰到 Tauri 线程已经初始化过的 MTA。
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("agentbell-pick-sound".into())
        .spawn(move || {
            let _ = tx.send(show_dialog());
        })
        .map_err(|e| format!("打不开文件选择框：{e}"))?;
    rx.recv().map_err(|e| format!("文件选择框异常退出：{e}"))?
}

/// 创建并配好打开对话框（过滤器、标题、必须是真实文件）。
/// 单独拆出来是为了能测：CLSID、接口、选项这些最容易写错的部分不用真人点开也能验证。
#[cfg(windows)]
fn build_dialog() -> Result<windows::Win32::UI::Shell::IFileOpenDialog, String> {
    use windows::core::w;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
    };

    let dialog: IFileOpenDialog = unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }
        .map_err(|e| format!("打不开文件选择框：{e}"))?;

    let filters = [COMDLG_FILTERSPEC {
        pszName: w!("音频文件"),
        pszSpec: w!("*.wav;*.mp3"),
    }];
    unsafe {
        let _ = dialog.SetFileTypes(&filters);
        if let Ok(options) = dialog.GetOptions() {
            let _ = dialog.SetOptions(
                options | FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST | FOS_FORCEFILESYSTEM,
            );
        }
        let _ = dialog.SetTitle(w!("选择提示音"));
        let _ = dialog.SetOkButtonLabel(w!("使用这个音频"));
    }
    Ok(dialog)
}

#[cfg(windows)]
fn show_dialog() -> Result<Option<PathBuf>, String> {
    use windows::Win32::System::Com::{
        CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::SIGDN_FILESYSPATH;

    // 用户点「取消」时 Show 返回 0x800704C7（HRESULT_FROM_WIN32(ERROR_CANCELLED)），不是故障。
    const CANCELLED: i32 = 0x8007_04C7u32 as i32;

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| -> Result<Option<PathBuf>, String> {
            let dialog = build_dialog()?;

            if let Err(err) = dialog.Show(None) {
                if err.code().0 == CANCELLED {
                    return Ok(None);
                }
                return Err(format!("文件选择框出错：{err}"));
            }

            let item = dialog.GetResult().map_err(|e| format!("取文件失败：{e}"))?;
            let raw = item
                .GetDisplayName(SIGDN_FILESYSPATH)
                .map_err(|e| format!("取路径失败：{e}"))?;
            let path = raw.to_string().map_err(|_| "路径不是有效的 Unicode".to_string());
            // GetDisplayName 分配的内存归调用方释放。
            CoTaskMemFree(Some(raw.0 as *const core::ffi::c_void));
            Ok(Some(PathBuf::from(path?)))
        })();
        CoUninitialize();
        result
    }
}

#[cfg(not(windows))]
pub fn pick() -> Result<Option<PathBuf>, String> {
    Err("当前平台暂不支持在设置页选择本地音频".into())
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
        assert!(validate(&wav).is_ok());
        assert!(validate(&mp3).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 扩展名是 .wav 但内容不是：改后缀、下载中断都会长这样，得挡在入库之前。
    #[test]
    fn rejects_fake_wav() {
        let dir = temp_dir("fake");
        let fake = write_file(&dir, "fake.wav", b"this is not a wav file at all");
        let err = validate(&fake).unwrap_err();
        assert!(err.contains("损坏"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_other_extensions() {
        let dir = temp_dir("reject");
        let txt = write_file(&dir, "notes.txt", b"hello");
        let err = validate(&txt).unwrap_err();
        assert!(err.contains("WAV"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_empty_and_missing_files() {
        let dir = temp_dir("empty");
        let empty = write_file(&dir, "empty.wav", b"");
        assert!(validate(&empty).is_err());
        assert!(validate(&dir.join("missing.wav")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_copies_into_target_and_cleans_old_ones() {
        let src_dir = temp_dir("src");
        let dst_dir = temp_dir("dst");
        // 目录里先放一个上一版提示音，换新之后应该被清掉。
        write_file(&dst_dir, "old.wav", b"old");

        let src = write_file(&src_dir, "ding.mp3", b"ID3-new");
        let stored = store_into(&src, &dst_dir).unwrap();

        assert_eq!(stored.file_name().unwrap(), "ding.mp3");
        assert_eq!(std::fs::read(&stored).unwrap(), b"ID3-new");
        assert!(!dst_dir.join("old.wav").exists(), "旧提示音应被清理");

        // 再喂一次同一个副本：不能把自己复制成空文件。
        let again = store_into(&stored, &dst_dir).unwrap();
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
        let built = build_dialog();
        let problem = built.as_ref().err().map(|e| e.to_string());
        // 先释放 COM 对象再退出套间，顺序反过来会在 Release 时踩空。
        drop(built);
        unsafe {
            CoUninitialize();
        }
        assert!(problem.is_none(), "{}", problem.unwrap_or_default());
    }
}
