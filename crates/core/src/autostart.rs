//! Windows 开机自启注册表（HKCU\...\Run\AgentBell）的读写封装。
//! 直接调用 Win32 UTF-16 接口（零外部依赖），避免 `reg.exe` 命令行闪烁黑窗，
//! 并原生支持含中文或空格的用户名与路径。

use std::path::Path;

pub const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const VALUE_NAME: &str = "AgentBell";

/// 拼装写入 Run 键的启动命令行：加双引号，避免用户名/路径里含空格时被拆段。
pub fn format_run_command(exe_path: &Path) -> String {
    let raw = exe_path.to_string_lossy();
    let trimmed = raw.trim().trim_matches('"');
    format!("\"{trimmed}\"")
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
        if needed == 0 {
            return Ok(Some(String::new()));
        }
        let mut buf = vec![0u8; needed as usize + 2];
        let mut actual_len = needed;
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

#[cfg(not(windows))]
pub fn read_run_value() -> Result<Option<String>, String> {
    Ok(None)
}

#[cfg(not(windows))]
pub fn write_run_value(_exe_path: &Path) -> Result<(), String> {
    Err("autostart is only supported on Windows".into())
}

#[cfg(not(windows))]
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
}
