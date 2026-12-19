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

fn read_audio_header(file: &mut std::fs::File) -> std::io::Result<([u8; 12], usize)> {
    use std::io::Read;
    let mut head = [0u8; 12];
    let mut filled = 0usize;
    while filled < head.len() {
        match file.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok((head, filled))
}

fn is_managed_sound_path_in(raw: &str, dir: &Path) -> bool {
    let trimmed = raw.trim();
    let candidate = Path::new(trimmed);
    let ext = extension(candidate);
    if trimmed.is_empty() || !ALLOWED.contains(&ext.as_str()) {
        return false;
    }
    let Ok(dir_canon) = dir.canonicalize() else {
        return false;
    };
    let Ok(file_canon) = candidate.canonicalize() else {
        return false;
    };
    if !file_canon.starts_with(&dir_canon) {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(&file_canon) else {
        return false;
    };
    let ok_meta = file
        .metadata()
        .map(|m| m.is_file() && m.len() > 0 && m.len() <= MAX_BYTES)
        .unwrap_or(false);
    if !ok_meta {
        return false;
    }
    let Ok((head, n)) = read_audio_header(&mut file) else {
        return false;
    };
    (ext == "wav" && looks_like_wav_bytes(&head[..n]))
        || (ext == "mp3" && looks_like_mp3_bytes(&head[..n]))
}

/// 校验文件路径是否安全地位于数据目录 sounds/ 内（防止 WebView 或导入配置传入 UNC/任意本地路径）。
pub fn is_managed_sound_path(raw: &str) -> bool {
    is_managed_sound_path_in(raw, &sounds_dir())
}

/// 只做检查、不搬文件：扩展名、大小与文件头在这里挡掉，错误信息直接给用户看
/// （报错按当前语言出，第 2 波五语；简中与改动前逐字一致）。
pub fn validate(path: &Path, lang: Lang) -> Result<(), String> {
    let ext = extension(path);
    if !ALLOWED.contains(&ext.as_str()) {
        return Err(t(Key::SndOnlyWavMp3, lang).to_string());
    }
    let mut file =
        std::fs::File::open(path).map_err(|_| t(Key::SndCannotRead, lang).to_string())?;
    let meta = file
        .metadata()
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
    // WAV/MP3 头一眼就能验：扩展名对、内容却是别的东西（改后缀、下载不全）时直接挡掉。
    let (head, n) =
        read_audio_header(&mut file).map_err(|_| t(Key::SndCannotRead, lang).to_string())?;
    if (ext == "wav" && !looks_like_wav_bytes(&head[..n]))
        || (ext == "mp3" && !looks_like_mp3_bytes(&head[..n]))
    {
        return Err(t(Key::SndWavBroken, lang).to_string());
    }
    Ok(())
}

fn looks_like_wav_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE"
}

fn looks_like_mp3_bytes(bytes: &[u8]) -> bool {
    (bytes.len() >= 3 && &bytes[0..3] == b"ID3")
        || (bytes.len() >= 2 && bytes[0] == 0xFF && (bytes[1] & 0xE0) == 0xE0)
}

/// 单次打开音频文件并完成大小、非空与魔数校验，消除校验与读取之间的空当及重复打开。
fn read_bounded_sound_bytes_with_cap(
    src: &Path,
    max_bytes: u64,
    lang: Lang,
) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let ext = extension(src);
    if !ALLOWED.contains(&ext.as_str()) {
        return Err(t(Key::SndOnlyWavMp3, lang).to_string());
    }
    let file = std::fs::File::open(src).map_err(|_| t(Key::SndCannotRead, lang).to_string())?;
    let meta = file
        .metadata()
        .map_err(|_| t(Key::SndCannotRead, lang).to_string())?;
    if !meta.is_file() {
        return Err(t(Key::SndNotFile, lang).to_string());
    }
    let mut buf = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| t1(Key::SndCopyFailed, lang, &e.to_string()))?;
    if buf.is_empty() {
        return Err(t(Key::SndEmptyFile, lang).to_string());
    }
    if (buf.len() as u64) > max_bytes {
        let reported = meta.len().max(buf.len() as u64);
        let mb = format!("{:.1}", reported as f64 / 1_048_576.0);
        return Err(t1(Key::SndTooLarge, lang, &mb));
    }
    if (ext == "wav" && !looks_like_wav_bytes(&buf))
        || (ext == "mp3" && !looks_like_mp3_bytes(&buf))
    {
        return Err(t(Key::SndWavBroken, lang).to_string());
    }
    Ok(buf)
}

pub fn store(src: &Path, lang: Lang) -> Result<PathBuf, String> {
    store_into(src, &sounds_dir(), lang)
}

/// 生成带短哈希前缀的安全副本名：不同目录里的同名音频互不覆盖，也不影响多槽位同时使用；
/// 对超长文件名主干截断至 80 字符并保留扩展名。
fn safe_stored_name_from_bytes(src: &Path, bytes: &[u8]) -> Result<String, ()> {
    let raw_name = src.file_name().ok_or(())?.to_string_lossy();
    let sanitized: String = raw_name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '"' | '\\' | '/' | ':' | '*' | '?' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    if sanitized.is_empty() {
        return Err(());
    }
    let trimmed_name = if let Some(dot) = sanitized.rfind('.') {
        let stem: String = sanitized[..dot].chars().take(80).collect();
        let ext = &sanitized[dot..];
        format!("{stem}{ext}")
    } else {
        sanitized.chars().take(80).collect()
    };
    // 使用轻量 FNV-1a 64 位哈希做内容区分，不引入新依赖。
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let short = format!("{:08x}", (hash >> 32) as u32);
    Ok(format!("{short}-{trimmed_name}"))
}

/// 复制到 `dir`，不再盲删同目录里的其他提示音——多个槽位（全局/分事件/按助手）
/// 会同时引用各自的文件，未被引用的旧副本改为在设置保存提交后由 [`prune_unreferenced`] 统一清理。
fn store_into(src: &Path, dir: &Path, lang: Lang) -> Result<PathBuf, String> {
    // 若用户直接选回已在 sounds_dir 里的副本，校验后原样返回，避免重复套一层哈希前缀。
    if let (Ok(src_c), Ok(dir_c)) = (src.canonicalize(), dir.canonicalize()) {
        if src_c.starts_with(&dir_c) {
            validate(src, lang)?;
            return Ok(src.to_path_buf());
        }
    }
    let bytes = read_bounded_sound_bytes_with_cap(src, MAX_BYTES, lang)?;
    std::fs::create_dir_all(dir).map_err(|e| t1(Key::SndMkdirFailed, lang, &e.to_string()))?;
    let name = safe_stored_name_from_bytes(src, &bytes)
        .map_err(|_| t(Key::SndBadName, lang).to_string())?;
    let target = dir.join(name);
    if !same_file(src, &target) {
        agentbell_core::util::atomic_write(&target, &bytes)
            .map_err(|e| t1(Key::SndCopyFailed, lang, &e.to_string()))?;
    }
    Ok(target)
}

/// 清理 `sounds/` 里已经不被任何设置槽位引用的旧提示音文件。
pub fn prune_unreferenced(referenced: &std::collections::HashSet<PathBuf>) {
    prune_unreferenced_in(&sounds_dir(), referenced);
}

fn prune_unreferenced_in(dir: &Path, referenced: &std::collections::HashSet<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let canon_refs: std::collections::HashSet<PathBuf> = referenced
        .iter()
        .filter_map(|p| p.canonicalize().ok())
        .collect();
    for entry in entries.flatten() {
        if !entry.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
            continue;
        }
        let path = entry.path();
        let keep = path
            .canonicalize()
            .map(|c| canon_refs.contains(&c))
            .unwrap_or(false);
        if !keep {
            let _ = std::fs::remove_file(path);
        }
    }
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

    let dialog: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }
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
            let _ = dialog
                .SetOptions(options | FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST | FOS_FORCEFILESYSTEM);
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
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let need_uninit = hr.0 == 0 || hr.0 == 1; // S_OK or S_FALSE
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
        if need_uninit {
            CoUninitialize();
        }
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
        let dir =
            std::env::temp_dir().join(format!("agentbell-sound-{tag}-{}", std::process::id()));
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
    fn store_preserves_other_slots_and_prunes_unreferenced() {
        let src_dir = temp_dir("src");
        let dst_dir = temp_dir("dst");
        let first_src = write_file(&src_dir, "first.wav", b"RIFF\x24\x00\x00\x00WAVEfmt ");
        let second_src = write_file(&src_dir, "second.mp3", b"ID3-new");
        let unused = write_file(&dst_dir, "old.wav", b"RIFF\x24\x00\x00\x00WAVEold ");

        let stored_1 = store_into(&first_src, &dst_dir, Lang::ZhCn).unwrap();
        let stored_2 = store_into(&second_src, &dst_dir, Lang::ZhCn).unwrap();

        assert!(
            stored_1.exists(),
            "存入第二个提示音不得删掉第一个槽位的文件"
        );
        assert!(stored_2.exists());
        assert_eq!(std::fs::read(&stored_2).unwrap(), b"ID3-new");

        // 再喂一次同一个副本：原样返回，不套双层前缀也不截断。
        let again = store_into(&stored_2, &dst_dir, Lang::ZhCn).unwrap();
        assert_eq!(again, stored_2);

        // 按引用集合清理未被引用的旧文件。
        let mut referenced = std::collections::HashSet::new();
        referenced.insert(stored_1.clone());
        referenced.insert(stored_2.clone());
        prune_unreferenced_in(&dst_dir, &referenced);
        assert!(stored_1.exists());
        assert!(stored_2.exists());
        assert!(!unused.exists(), "未被引用的旧文件应被清理");

        let _ = std::fs::remove_dir_all(&src_dir);
        let _ = std::fs::remove_dir_all(&dst_dir);
    }

    #[test]
    fn rejects_fake_mp3() {
        let dir = temp_dir("fake-mp3");
        let fake = write_file(&dir, "fake.mp3", b"not an mp3 file");
        assert!(validate(&fake, Lang::ZhCn).is_err());
        let _ = std::fs::remove_dir_all(&dir);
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

    #[test]
    fn store_truncates_overlong_filename_and_preserves_extension() {
        let src_dir = temp_dir("long-src");
        let dst_dir = temp_dir("long-dst");
        let long_name = format!("{}.mp3", "a".repeat(120));
        let src = write_file(&src_dir, &long_name, b"ID3-long-audio");
        let stored = store_into(&src, &dst_dir, Lang::En).unwrap();
        let file_name = stored.file_name().unwrap().to_string_lossy();
        assert!(file_name.ends_with(".mp3"), "{file_name}");
        // 8-char hash + '-' + 80-char stem + '.mp3' = 93
        assert_eq!(file_name.len(), 93, "{file_name}");
        assert_eq!(std::fs::read(&stored).unwrap(), b"ID3-long-audio");
        let _ = std::fs::remove_dir_all(&src_dir);
        let _ = std::fs::remove_dir_all(&dst_dir);
    }

    #[test]
    fn read_bounded_sound_bytes_rejects_oversized_empty_and_bad_magic() {
        let dir = temp_dir("bounded");
        let ok = write_file(&dir, "ok.wav", b"RIFF\x24\x00\x00\x00WAVEfmt ");
        assert_eq!(
            read_bounded_sound_bytes_with_cap(&ok, 32, Lang::En).unwrap(),
            b"RIFF\x24\x00\x00\x00WAVEfmt "
        );
        assert!(read_bounded_sound_bytes_with_cap(&ok, 10, Lang::En).is_err());

        let empty = write_file(&dir, "empty.mp3", b"");
        assert!(read_bounded_sound_bytes_with_cap(&empty, 32, Lang::En).is_err());

        let bad_magic = write_file(&dir, "bad.mp3", b"not-an-mp3");
        assert!(read_bounded_sound_bytes_with_cap(&bad_magic, 32, Lang::En).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn is_managed_sound_path_in_enforces_dir_and_magic() {
        let managed = temp_dir("managed-ok");
        let outside = temp_dir("managed-out");
        let wav = write_file(&managed, "ok.wav", b"RIFF\x24\x00\x00\x00WAVEfmt ");
        let mp3 = write_file(&managed, "ok.mp3", b"ID3....");
        let fake_wav = write_file(&managed, "fake.wav", b"not-a-wav-file");
        let fake_mp3 = write_file(&managed, "fake.mp3", b"not-an-mp3-file");
        let ext_wav = write_file(&outside, "ext.wav", b"RIFF\x24\x00\x00\x00WAVEfmt ");

        assert!(is_managed_sound_path_in(&wav.to_string_lossy(), &managed));
        assert!(is_managed_sound_path_in(&mp3.to_string_lossy(), &managed));
        assert!(!is_managed_sound_path_in(
            &fake_wav.to_string_lossy(),
            &managed
        ));
        assert!(!is_managed_sound_path_in(
            &fake_mp3.to_string_lossy(),
            &managed
        ));
        assert!(!is_managed_sound_path_in(
            &ext_wav.to_string_lossy(),
            &managed
        ));

        let _ = std::fs::remove_dir_all(&managed);
        let _ = std::fs::remove_dir_all(&outside);
    }
}
