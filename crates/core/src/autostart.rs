//! 开机自启跨平台封装：
//! - Windows：直接调用 Win32 UTF-16 接口读写 `HKCU\...\Run\AgentBell`（零外部依赖，无黑窗）。
//! - macOS：读写 `~/Library/LaunchAgents/com.agentbell.desktop.plist`（LaunchAgent）。
//! - Linux：读写 `$XDG_CONFIG_HOME/autostart/agentbell.desktop`（缺省 `~/.config/autostart/agentbell.desktop`）。

use std::path::{Path, PathBuf};

pub const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const VALUE_NAME: &str = "AgentBell";
pub const MACOS_LAUNCH_AGENT_LABEL: &str = "com.agentbell.desktop";
pub const LINUX_AUTOSTART_FILE: &str = "agentbell.desktop";

/// 拼装写入 Windows Run 键的启动命令行：加双引号并清除控制字符与内嵌引号，避免路径拆分或参数注入。
pub fn format_run_command(exe_path: &Path) -> String {
    let raw = exe_path.to_string_lossy();
    let clean: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control() && *c != '"')
        .collect();
    format!("\"{clean}\"")
}

/// XML 文本转义（macOS LaunchAgent plist 用）。
pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch as u32, 0x00..=0x08 | 0x0B | 0x0C | 0x0E..=0x1F) {
            continue;
        }
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// 单遍 XML 实体反转义（避免 `&amp;lt;` 被二次误解成 `<`）。
pub fn xml_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp..];
        if let Some(semi) = after.find(';') {
            let entity = &after[..=semi];
            let decoded = match entity {
                "&amp;" => Some('&'),
                "&lt;" => Some('<'),
                "&gt;" => Some('>'),
                "&quot;" => Some('"'),
                "&apos;" => Some('\''),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &after[1..];
    }
    out.push_str(rest);
    out
}

/// 根据用户主目录计算 macOS LaunchAgent plist 路径。
pub fn macos_plist_path_from_home(home: &Path) -> PathBuf {
    home.join("Library")
        .join("LaunchAgents")
        .join(format!("{MACOS_LAUNCH_AGENT_LABEL}.plist"))
}

/// 生成 macOS LaunchAgent plist 内容。
pub fn format_macos_launch_agent_plist(exe_path: &Path) -> String {
    let exe = xml_escape(&exe_path.to_string_lossy());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
  <key>Label</key>\n\
  <string>{MACOS_LAUNCH_AGENT_LABEL}</string>\n\
  <key>ProgramArguments</key>\n\
  <array>\n\
    <string>{exe}</string>\n\
  </array>\n\
  <key>RunAtLoad</key>\n\
  <true/>\n\
  <key>KeepAlive</key>\n\
  <false/>\n\
</dict>\n\
</plist>\n"
    )
}

/// 从 macOS LaunchAgent plist 中提取 `ProgramArguments` 数组的首项程序路径。
pub fn parse_macos_launch_agent_program(plist: &str) -> Option<String> {
    let key_idx = plist.find("<key>ProgramArguments</key>")?;
    let after_key = &plist[key_idx + "<key>ProgramArguments</key>".len()..];
    let arr_start = after_key.find("<array>")?;
    let after_arr = &after_key[arr_start + "<array>".len()..];
    let arr_end = after_arr.find("</array>")?;
    let arr_body = &after_arr[..arr_end];
    let s_start = arr_body.find("<string>")?;
    let after_s = &arr_body[s_start + "<string>".len()..];
    let s_end = after_s.find("</string>")?;
    let decoded = xml_unescape(after_s[..s_end].trim());
    (!decoded.is_empty()).then_some(decoded)
}

/// 计算 Linux XDG Autostart `.desktop` 文件路径。
pub fn linux_desktop_path(xdg_config_home: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    if let Some(xdg) = xdg_config_home.filter(|p| !p.as_os_str().is_empty()) {
        return Some(xdg.join("autostart").join(LINUX_AUTOSTART_FILE));
    }
    home.filter(|p| !p.as_os_str().is_empty()).map(|h| {
        h.join(".config")
            .join("autostart")
            .join(LINUX_AUTOSTART_FILE)
    })
}

fn escape_desktop_exec_arg(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control() {
            continue;
        }
        match ch {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str(r#"\""#),
            '$' => out.push_str(r"\$"),
            '`' => out.push_str(r"\`"),
            '%' => out.push_str("%%"),
            _ => out.push(ch),
        }
    }
    out
}

fn unescape_desktop_exec_arg(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(&next) = chars.peek() {
                if matches!(next, '\\' | '"' | '$' | '`') {
                    out.push(next);
                    chars.next();
                    continue;
                }
            }
        } else if ch == '%' && chars.peek() == Some(&'%') {
            out.push('%');
            chars.next();
            continue;
        }
        out.push(ch);
    }
    out
}

/// 生成 Linux XDG Autostart `.desktop` 文件内容。
pub fn format_linux_autostart_desktop(exe_path: &Path) -> String {
    let escaped = escape_desktop_exec_arg(&exe_path.to_string_lossy());
    format!(
        "[Desktop Entry]\n\
Type=Application\n\
Version=1.0\n\
Name=AgentBell\n\
Comment=Desktop alerts for AI coding assistants\n\
Exec=\"{escaped}\"\n\
Terminal=false\n\
X-GNOME-Autostart-enabled=true\n"
    )
}

/// 从 Linux `.desktop` 文件的 `[Desktop Entry]` 段解析 `Exec=` 指向的程序路径。
pub fn parse_linux_autostart_exec(desktop: &str) -> Option<String> {
    let mut in_entry = false;
    for line in desktop.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_entry = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some(val) = trimmed.strip_prefix("Exec=") {
            let val = val.trim();
            if val.is_empty() {
                return None;
            }
            let inner = if let Some(rest) = val.strip_prefix('"') {
                // 扫描到首个未转义的双引号。
                let mut end = None;
                let mut escaped = false;
                for (idx, ch) in rest.char_indices() {
                    if escaped {
                        escaped = false;
                        continue;
                    }
                    if ch == '\\' {
                        escaped = true;
                        continue;
                    }
                    if ch == '"' {
                        end = Some(idx);
                        break;
                    }
                }
                &rest[..end.unwrap_or(rest.len())]
            } else {
                val.split_whitespace().next().unwrap_or("")
            };
            let decoded = unescape_desktop_exec_arg(inner);
            return (!decoded.is_empty()).then_some(decoded);
        }
    }
    None
}

#[cfg(windows)]
mod win {
    use super::{format_run_command, RUN_SUBKEY, VALUE_NAME};
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::Path;

    type Hkey = isize;
    type Lstatus = i32;
    type Dword = u32;

    const HKEY_CURRENT_USER: Hkey = 0x8000_0001u32 as i32 as isize;
    const KEY_QUERY_VALUE: Dword = 0x0001;
    const KEY_SET_VALUE: Dword = 0x0002;
    const REG_SZ: Dword = 1;
    const REG_EXPAND_SZ: Dword = 2;
    const ERROR_SUCCESS: Lstatus = 0;
    const ERROR_FILE_NOT_FOUND: Lstatus = 2;
    const ERROR_MORE_DATA: Lstatus = 234;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            hkey: Hkey,
            sub_key: *const u16,
            options: Dword,
            sam_desired: Dword,
            result: *mut Hkey,
        ) -> Lstatus;
        fn RegQueryValueExW(
            hkey: Hkey,
            value_name: *const u16,
            reserved: *const Dword,
            value_type: *mut Dword,
            data: *mut u8,
            data_len: *mut Dword,
        ) -> Lstatus;
        fn RegSetValueExW(
            hkey: Hkey,
            value_name: *const u16,
            reserved: Dword,
            value_type: Dword,
            data: *const u8,
            data_len: Dword,
        ) -> Lstatus;
        fn RegDeleteValueW(hkey: Hkey, value_name: *const u16) -> Lstatus;
        fn RegCloseKey(hkey: Hkey) -> Lstatus;
    }

    struct KeyGuard(Hkey);
    impl Drop for KeyGuard {
        fn drop(&mut self) {
            if self.0 != 0 {
                // SAFETY: 句柄由 RegOpenKeyExW 成功返回，仅在此处关闭一次。
                unsafe {
                    let _ = RegCloseKey(self.0);
                }
            }
        }
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn open_run_key(access: Dword) -> Result<Option<KeyGuard>, String> {
        let subkey = to_wide_null(RUN_SUBKEY);
        let mut hkey: Hkey = 0;
        // SAFETY: subkey 以 NUL 结尾，hkey 指向栈上有效变量。
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, access, &mut hkey) };
        match status {
            ERROR_SUCCESS => Ok(Some(KeyGuard(hkey))),
            ERROR_FILE_NOT_FOUND => Ok(None),
            code => Err(format!("RegOpenKeyExW failed: error {code}")),
        }
    }

    pub fn read_run_value() -> Result<Option<String>, String> {
        let Some(key) = open_run_key(KEY_QUERY_VALUE)? else {
            return Ok(None);
        };
        let name = to_wide_null(VALUE_NAME);
        let mut value_type: Dword = 0;
        let mut needed: Dword = 0;
        // SAFETY: data 为空指针用于查询所需字节数。
        let status = unsafe {
            RegQueryValueExW(
                key.0,
                name.as_ptr(),
                std::ptr::null(),
                &mut value_type,
                std::ptr::null_mut(),
                &mut needed,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if status != ERROR_SUCCESS && status != ERROR_MORE_DATA {
            return Err(format!(
                "RegQueryValueExW size query failed: error {status}"
            ));
        }
        if value_type != REG_SZ && value_type != REG_EXPAND_SZ {
            return Ok(None);
        }
        const MAX_REG_VALUE_BYTES: Dword = 64 * 1024;
        if needed == 0 {
            return Ok(Some(String::new()));
        }
        if needed > MAX_REG_VALUE_BYTES {
            return Err("registry autostart value exceeds 64 KiB".into());
        }
        let mut buf = vec![0u8; needed as usize + 2];
        let mut actual_len = buf.len() as Dword;
        // SAFETY: buf 至少容纳 needed 字节，且多留 2 字节防止未以 NUL 结尾的注册表值。
        let status = unsafe {
            RegQueryValueExW(
                key.0,
                name.as_ptr(),
                std::ptr::null(),
                &mut value_type,
                buf.as_mut_ptr(),
                &mut actual_len,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if status != ERROR_SUCCESS {
            return Err(format!("RegQueryValueExW failed: error {status}"));
        }
        let byte_len = (actual_len as usize).min(buf.len());
        let units: Vec<u16> = buf[..byte_len]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .take_while(|&u| u != 0)
            .collect();
        Ok(Some(
            OsString::from_wide(&units).to_string_lossy().into_owned(),
        ))
    }

    pub fn write_run_value(exe_path: &Path) -> Result<(), String> {
        let Some(key) = open_run_key(KEY_SET_VALUE)? else {
            return Err("HKCU Run registry key not found".into());
        };
        let name = to_wide_null(VALUE_NAME);
        let wide_val = to_wide_null(&format_run_command(exe_path));
        let byte_len = u32::try_from(wide_val.len() * 2)
            .map_err(|_| "autostart command too long".to_string())?;
        // SAFETY: wide_val 为有效 UTF-16 NUL 结尾缓冲区，byte_len 为其确切字节长度。
        let status = unsafe {
            RegSetValueExW(
                key.0,
                name.as_ptr(),
                0,
                REG_SZ,
                wide_val.as_ptr() as *const u8,
                byte_len,
            )
        };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!("RegSetValueExW failed: error {status}"))
        }
    }

    pub fn delete_run_value() -> Result<(), String> {
        let Some(key) = open_run_key(KEY_SET_VALUE)? else {
            return Ok(());
        };
        let name = to_wide_null(VALUE_NAME);
        // SAFETY: key.0 为有效打开的注册表句柄，name 以 NUL 结尾。
        let status = unsafe { RegDeleteValueW(key.0, name.as_ptr()) };
        match status {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
            code => Err(format!("RegDeleteValueW failed: error {code}")),
        }
    }
}

#[cfg(windows)]
pub use win::{delete_run_value, read_run_value, write_run_value};

#[cfg(target_os = "macos")]
mod macos {
    use super::{
        format_macos_launch_agent_plist, macos_plist_path_from_home,
        parse_macos_launch_agent_program,
    };
    use std::path::{Path, PathBuf};

    fn plist_path() -> Option<PathBuf> {
        crate::paths::home_dir().map(|h| macos_plist_path_from_home(&h))
    }

    pub fn read_run_value() -> Result<Option<String>, String> {
        let Some(path) = plist_path() else {
            return Ok(None);
        };
        match crate::util::read_bounded_string(&path, 256 * 1024) {
            Ok(raw) => Ok(parse_macos_launch_agent_program(&raw)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.to_string()),
        }
    }

    pub fn write_run_value(exe_path: &Path) -> Result<(), String> {
        let path = plist_path().ok_or_else(|| "cannot locate user home directory".to_string())?;
        let content = format_macos_launch_agent_plist(exe_path);
        crate::util::atomic_write(&path, content.as_bytes()).map_err(|e| e.to_string())
    }

    pub fn delete_run_value() -> Result<(), String> {
        let Some(path) = plist_path() else {
            return Ok(());
        };
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err.to_string()),
        }
    }
}

#[cfg(target_os = "macos")]
pub use macos::{delete_run_value, read_run_value, write_run_value};

#[cfg(all(unix, not(target_os = "macos")))]
mod linux {
    use super::{format_linux_autostart_desktop, linux_desktop_path, parse_linux_autostart_exec};
    use std::path::{Path, PathBuf};

    fn desktop_path() -> Option<PathBuf> {
        let xdg = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let home = crate::paths::home_dir();
        linux_desktop_path(xdg.as_deref(), home.as_deref())
    }

    pub fn read_run_value() -> Result<Option<String>, String> {
        let Some(path) = desktop_path() else {
            return Ok(None);
        };
        match crate::util::read_bounded_string(&path, 256 * 1024) {
            Ok(raw) => Ok(parse_linux_autostart_exec(&raw)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.to_string()),
        }
    }

    pub fn write_run_value(exe_path: &Path) -> Result<(), String> {
        let path = desktop_path().ok_or_else(|| "cannot locate autostart directory".to_string())?;
        let content = format_linux_autostart_desktop(exe_path);
        crate::util::atomic_write(&path, content.as_bytes()).map_err(|e| e.to_string())
    }

    pub fn delete_run_value() -> Result<(), String> {
        let Some(path) = desktop_path() else {
            return Ok(());
        };
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err.to_string()),
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub use linux::{delete_run_value, read_run_value, write_run_value};

#[cfg(all(not(windows), not(unix)))]
pub fn read_run_value() -> Result<Option<String>, String> {
    Ok(None)
}

#[cfg(all(not(windows), not(unix)))]
pub fn write_run_value(_exe_path: &Path) -> Result<(), String> {
    Err("autostart is not supported on this platform".into())
}

#[cfg(all(not(windows), not(unix)))]
pub fn delete_run_value() -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_run_command_quotes_spaces_and_unicode() {
        assert_eq!(
            format_run_command(Path::new(
                r"C:\Users\张三 Lee\AppData\Local\Programs\AgentBell\agentbell.exe"
            )),
            r#""C:\Users\张三 Lee\AppData\Local\Programs\AgentBell\agentbell.exe""#
        );
        // 已带引号时不重复嵌套引号。
        assert_eq!(
            format_run_command(Path::new(r#""C:\AgentBell\agentbell.exe""#)),
            r#""C:\AgentBell\agentbell.exe""#
        );
    }

    #[test]
    fn macos_plist_roundtrip_escapes_special_chars() {
        let exe = "/Users/张三 A&B/Library/Application Support/AgentBell/bin/agentbell<1>\"test\"";
        let plist = format_macos_launch_agent_plist(Path::new(exe));
        assert!(plist.contains(MACOS_LAUNCH_AGENT_LABEL));
        assert!(plist.contains("<key>RunAtLoad</key>"));
        assert!(!plist.contains("A&B/"));
        assert_eq!(
            parse_macos_launch_agent_program(&plist).as_deref(),
            Some(exe)
        );
        assert_eq!(xml_unescape("&amp;lt;"), "&lt;");
        assert_eq!(
            macos_plist_path_from_home(Path::new("/Users/alice")),
            PathBuf::from("/Users/alice/Library/LaunchAgents/com.agentbell.desktop.plist")
        );
    }

    #[test]
    fn linux_desktop_roundtrip_escapes_special_chars() {
        let exe = "/home/张三/$HOME/my \"app\"/100%/agentbell";
        let desktop = format_linux_autostart_desktop(Path::new(exe));
        assert!(desktop.contains("[Desktop Entry]"));
        assert!(desktop.contains("X-GNOME-Autostart-enabled=true"));
        assert_eq!(parse_linux_autostart_exec(&desktop).as_deref(), Some(exe));
        assert_eq!(
            parse_linux_autostart_exec("[Desktop Entry]\nExec=/usr/bin/agentbell --flag\n")
                .as_deref(),
            Some("/usr/bin/agentbell")
        );
        assert_eq!(
            linux_desktop_path(Some(Path::new("/tmp/xdg")), Some(Path::new("/home/alice"))),
            Some(PathBuf::from("/tmp/xdg/autostart/agentbell.desktop"))
        );
        assert_eq!(
            linux_desktop_path(None, Some(Path::new("/home/alice"))),
            Some(PathBuf::from(
                "/home/alice/.config/autostart/agentbell.desktop"
            ))
        );
        assert_eq!(linux_desktop_path(Some(Path::new("")), None), None);
    }

    #[test]
    fn autostart_formatters_strip_control_chars_and_embedded_quotes() {
        let win_cmd = format_run_command(Path::new("C:\\App\" /c calc\r\n\\agentbell.exe"));
        assert!(win_cmd.starts_with('"') && win_cmd.ends_with('"'));
        let inner = &win_cmd[1..win_cmd.len() - 1];
        assert!(!inner.contains('"'), "{win_cmd}");
        assert!(!inner.contains('\r') && !inner.contains('\n'), "{win_cmd}");

        let desktop = format_linux_autostart_desktop(Path::new("/opt/app\nExec=evil\r/agentbell"));
        assert_eq!(
            desktop.lines().filter(|l| l.starts_with("Exec=")).count(),
            1,
            "{desktop}"
        );
        assert!(!desktop.contains('\r'), "{desktop}");

        let plist = format_macos_launch_agent_plist(Path::new("/opt/app\0\x07/agentbell"));
        assert!(!plist.contains('\0') && !plist.contains('\x07'), "{plist}");
        assert_eq!(
            parse_macos_launch_agent_program(&plist).as_deref(),
            Some("/opt/app/agentbell")
        );
    }
}
