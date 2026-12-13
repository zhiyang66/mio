use anyhow::{anyhow, Context, Result};
#[cfg(any(target_os = "macos", target_os = "windows", test))]
use std::path::Path;
#[cfg(any(target_os = "macos", target_os = "linux", test))]
use std::path::PathBuf;

#[cfg(any(target_os = "linux", test))]
fn escape_desktop_exec(path: &str) -> String {
    let escaped = path.replace('\\', "\\\\").replace('"', "\\\"");
    if escaped.contains(' ')
        || escaped.contains('\t')
        || escaped.contains('"')
        || escaped.contains('\\')
    {
        format!("\"{}\"", escaped)
    } else {
        escaped
    }
}

#[cfg(any(target_os = "macos", test))]
fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(any(target_os = "macos", test))]
fn extract_macos_app_bundle(exe_path: &Path) -> Option<PathBuf> {
    let s = exe_path.to_string_lossy();
    let marker = ".app/Contents/MacOS/";
    let idx = s.find(marker)?;
    Some(PathBuf::from(&s[..idx + 4]))
}

#[cfg(any(target_os = "linux", test))]
fn desktop_entry_is_active(content: &str) -> bool {
    for raw in content.lines() {
        let line = raw.trim();
        if line.eq_ignore_ascii_case("Hidden=true")
            || line.eq_ignore_ascii_case("X-GNOME-Autostart-enabled=false")
        {
            return false;
        }
    }
    true
}

#[cfg(any(target_os = "linux", test))]
fn desktop_entry_matches_exec(content: &str, expected_exec: &str) -> bool {
    if !desktop_entry_is_active(content) {
        return false;
    }
    let want = format!("Exec={}", expected_exec);
    content.lines().any(|line| line.trim() == want)
}

#[cfg(any(target_os = "windows", test))]
fn normalize_win_run_target(raw: &str) -> String {
    let trimmed = raw.trim();
    let unquoted = if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    };
    let no_verbatim = if let Some(rest) = unquoted.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{}", rest)
    } else if let Some(rest) = unquoted.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        unquoted.to_string()
    };
    no_verbatim.replace('/', "\\").to_ascii_lowercase()
}

#[cfg(any(target_os = "windows", test))]
fn windows_run_value_matches_exe(reg_value: &str, current_exe: &Path) -> bool {
    let cur = normalize_win_run_target(&current_exe.to_string_lossy());
    let val = normalize_win_run_target(reg_value);
    !cur.is_empty() && cur == val
}

#[cfg(target_os = "linux")]
fn linux_autostart_path() -> Result<PathBuf> {
    let cfg_dir = dirs::config_dir()
        .ok_or_else(|| anyhow!("无法定位用户配置目录 (~/.config)"))?;
    Ok(cfg_dir.join("autostart").join("kaze.desktop"))
}

#[cfg(target_os = "linux")]
fn linux_current_target() -> Result<PathBuf> {
    Ok(std::env::var("APPIMAGE")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or(std::env::current_exe().context("无法获取当前客户端可执行文件路径")?))
}

#[cfg(target_os = "macos")]
fn macos_plist_path() -> Result<PathBuf> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("无法定位用户主目录"))?;
    Ok(home
        .join("Library")
        .join("LaunchAgents")
        .join("io.kaze.mihomo.plist"))
}

#[cfg(target_os = "windows")]
mod win_reg {
    use anyhow::{anyhow, Result};
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    pub const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    pub const RUN_VALUE: &str = "Mio";
    pub const RUN_LEGACY_VALUE: &str = "MihomoMetaDesktop";

    type HKEY = isize;
    const HKEY_CURRENT_USER: HKEY = 0x8000_0001_u32 as i32 as isize;
    const KEY_QUERY_VALUE: u32 = 0x0001;
    const KEY_SET_VALUE: u32 = 0x0002;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_FILE_NOT_FOUND: i32 = 2;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            h_key: HKEY,
            lp_sub_key: *const u16,
            ul_options: u32,
            sam_desired: u32,
            phk_result: *mut HKEY,
        ) -> i32;
        fn RegCreateKeyExW(
            h_key: HKEY,
            lp_sub_key: *const u16,
            reserved: u32,
            lp_class: *const u16,
            dw_options: u32,
            sam_desired: u32,
            lp_security_attributes: *mut std::ffi::c_void,
            phk_result: *mut HKEY,
            lpdw_disposition: *mut u32,
        ) -> i32;
        fn RegQueryValueExW(
            h_key: HKEY,
            lp_value_name: *const u16,
            lp_reserved: *mut u32,
            lp_type: *mut u32,
            lp_data: *mut u8,
            lpcb_data: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            h_key: HKEY,
            lp_value_name: *const u16,
            reserved: u32,
            dw_type: u32,
            lp_data: *const u8,
            cb_data: u32,
        ) -> i32;
        fn RegDeleteValueW(h_key: HKEY, lp_value_name: *const u16) -> i32;
        fn RegCloseKey(h_key: HKEY) -> i32;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn read_run_value(value_name: &str) -> Option<String> {
        let subkey = to_wide(RUN_SUBKEY);
        let name = to_wide(value_name);
        let mut hkey: HKEY = 0;
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut hkey,
            )
        };
        if rc != ERROR_SUCCESS {
            return None;
        }
        let mut val_type: u32 = 0;
        let mut byte_len: u32 = 0;
        let rc_size = unsafe {
            RegQueryValueExW(
                hkey,
                name.as_ptr(),
                std::ptr::null_mut(),
                &mut val_type,
                std::ptr::null_mut(),
                &mut byte_len,
            )
        };
        if rc_size != ERROR_SUCCESS
            || byte_len == 0
            || byte_len > 65536
            || (val_type != REG_SZ && val_type != REG_EXPAND_SZ)
        {
            unsafe {
                RegCloseKey(hkey);
            }
            return None;
        }
        let mut buf = vec![0u8; byte_len as usize];
        let rc_read = unsafe {
            RegQueryValueExW(
                hkey,
                name.as_ptr(),
                std::ptr::null_mut(),
                &mut val_type,
                buf.as_mut_ptr(),
                &mut byte_len,
            )
        };
        unsafe {
            RegCloseKey(hkey);
        }
        if rc_read != ERROR_SUCCESS || (val_type != REG_SZ && val_type != REG_EXPAND_SZ) {
            return None;
        }
        let u16_len = ((byte_len as usize).min(buf.len())) / 2;
        let mut wide = Vec::with_capacity(u16_len);
        for chunk in buf[..u16_len * 2].chunks_exact(2) {
            wide.push(u16::from_le_bytes([chunk[0], chunk[1]]));
        }
        while wide.last() == Some(&0) {
            wide.pop();
        }
        let decoded = String::from_utf16_lossy(&wide);
        if decoded.trim().is_empty() {
            None
        } else {
            Some(decoded)
        }
    }

    const STARTUP_APPROVED_SUBKEY: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    const REG_BINARY: u32 = 3;

    /// Returns `true` if Windows 10/11 Task Manager explicitly disabled this Run entry.
    pub fn is_startup_approved_disabled(value_name: &str) -> bool {
        let subkey = to_wide(STARTUP_APPROVED_SUBKEY);
        let name = to_wide(value_name);
        let mut hkey: HKEY = 0;
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut hkey,
            )
        };
        if rc != ERROR_SUCCESS {
            return false;
        }
        let mut val_type: u32 = 0;
        let mut buf = [0u8; 32];
        let mut byte_len: u32 = buf.len() as u32;
        let rc_read = unsafe {
            RegQueryValueExW(
                hkey,
                name.as_ptr(),
                std::ptr::null_mut(),
                &mut val_type,
                buf.as_mut_ptr(),
                &mut byte_len,
            )
        };
        unsafe {
            RegCloseKey(hkey);
        }
        if rc_read != ERROR_SUCCESS || val_type != REG_BINARY || byte_len == 0 {
            return false;
        }
        // Windows marks enabled entries with leading byte 0x02 or 0x06; odd values (e.g. 0x03) are disabled
        !matches!(buf[0], 0x02 | 0x06)
    }

    /// Clears any Task Manager StartupApproved override so enabling autostart actually takes effect.
    pub fn clear_startup_approved(value_name: &str) {
        let subkey = to_wide(STARTUP_APPROVED_SUBKEY);
        let name = to_wide(value_name);
        let mut hkey: HKEY = 0;
        let rc_open = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if rc_open == ERROR_SUCCESS {
            unsafe {
                let _ = RegDeleteValueW(hkey, name.as_ptr());
                RegCloseKey(hkey);
            }
        }
    }

    pub fn write_run_value(value_name: &str, value: &str) -> Result<()> {
        let subkey = to_wide(RUN_SUBKEY);
        let name = to_wide(value_name);
        let wide_val = to_wide(value);
        let mut hkey: HKEY = 0;
        let rc_open = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                std::ptr::null(),
                0,
                KEY_SET_VALUE,
                std::ptr::null_mut(),
                &mut hkey,
                std::ptr::null_mut(),
            )
        };
        if rc_open != ERROR_SUCCESS {
            return Err(anyhow!(
                "打开 Windows 开机自启注册表项失败 (code {})",
                rc_open
            ));
        }
        let byte_len = (wide_val.len() * std::mem::size_of::<u16>()) as u32;
        let rc_set = unsafe {
            RegSetValueExW(
                hkey,
                name.as_ptr(),
                0,
                REG_SZ,
                wide_val.as_ptr().cast::<u8>(),
                byte_len,
            )
        };
        unsafe {
            RegCloseKey(hkey);
        }
        if rc_set != ERROR_SUCCESS {
            return Err(anyhow!(
                "写入 Windows 开机自启注册表项失败 (code {})",
                rc_set
            ));
        }
        Ok(())
    }

    pub fn delete_run_value(value_name: &str) -> Result<()> {
        let subkey = to_wide(RUN_SUBKEY);
        let name = to_wide(value_name);
        let mut hkey: HKEY = 0;
        let rc_open = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if rc_open == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if rc_open != ERROR_SUCCESS {
            return Err(anyhow!(
                "打开 Windows 开机自启注册表项失败 (code {})",
                rc_open
            ));
        }
        let rc_del = unsafe { RegDeleteValueW(hkey, name.as_ptr()) };
        unsafe {
            RegCloseKey(hkey);
        }
        if rc_del == ERROR_SUCCESS || rc_del == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(anyhow!(
                "删除 Windows 开机自启注册表项失败 (code {})",
                rc_del
            ))
        }
    }
}

pub fn is_enabled() -> bool {
    #[cfg(target_os = "linux")]
    {
        let Ok(path) = linux_autostart_path() else {
            return false;
        };
        let Ok(content) = std::fs::read_to_string(&path) else {
            return false;
        };
        desktop_entry_is_active(&content)
    }

    #[cfg(target_os = "macos")]
    {
        macos_plist_path().map(|p| p.is_file()).unwrap_or(false)
    }

    #[cfg(target_os = "windows")]
    {
        let has_current = win_reg::read_run_value(win_reg::RUN_VALUE).is_some()
            && !win_reg::is_startup_approved_disabled(win_reg::RUN_VALUE);
        let has_legacy = win_reg::read_run_value(win_reg::RUN_LEGACY_VALUE).is_some()
            && !win_reg::is_startup_approved_disabled(win_reg::RUN_LEGACY_VALUE);
        has_current || has_legacy
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        false
    }
}

/// Reconciles persisted `launch_at_login` preference with the OS startup entry on boot.
/// If the user enabled autostart in `config.json` but an installer upgrade cleared the
/// OS entry or moved the executable path, this automatically restores and repairs it.
pub fn reconcile_on_startup(configured_enabled: bool) -> bool {
    if !configured_enabled {
        return is_enabled();
    }

    #[cfg(target_os = "windows")]
    {
        let needs_repair = match std::env::current_exe() {
            Ok(exe) => match win_reg::read_run_value(win_reg::RUN_VALUE) {
                Some(val) => {
                    !windows_run_value_matches_exe(&val, &exe)
                        || win_reg::is_startup_approved_disabled(win_reg::RUN_VALUE)
                        || win_reg::read_run_value(win_reg::RUN_LEGACY_VALUE).is_some()
                }
                None => true,
            },
            Err(_) => !is_enabled(),
        };
        if needs_repair {
            let _ = set_enabled(true);
        }
        return is_enabled();
    }

    #[cfg(target_os = "linux")]
    {
        let needs_repair = match (linux_autostart_path(), linux_current_target()) {
            (Ok(path), Ok(target)) => match std::fs::read_to_string(&path) {
                Ok(content) => {
                    let expected = escape_desktop_exec(&target.to_string_lossy());
                    !desktop_entry_matches_exec(&content, &expected)
                }
                Err(_) => true,
            },
            _ => !is_enabled(),
        };
        if needs_repair {
            let _ = set_enabled(true);
        }
        return is_enabled();
    }

    #[cfg(target_os = "macos")]
    {
        let needs_repair = match (macos_plist_path(), std::env::current_exe()) {
            (Ok(path), Ok(exe)) => match std::fs::read_to_string(&path) {
                Ok(content) => {
                    let expected_target = extract_macos_app_bundle(&exe).unwrap_or(exe);
                    let expected_xml = format!("<string>{}</string>", xml_escape(&expected_target.to_string_lossy()));
                    !content.contains(&expected_xml)
                }
                Err(_) => true,
            },
            _ => !is_enabled(),
        };
        if needs_repair {
            let _ = set_enabled(true);
        }
        return is_enabled();
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        false
    }
}

pub fn set_enabled(enable: bool) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        let path = linux_autostart_path()?;
        if !enable {
            match std::fs::remove_file(&path) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(e).context("移除开机自启配置失败"),
            }
        }
        let target = linux_current_target()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).context("创建 autostart 目录失败")?;
        }
        let exec_val = escape_desktop_exec(&target.to_string_lossy());
        let content = format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Version=1.0\n\
             Name=Mio\n\
             Comment=Lightweight cross-platform proxy client powered by Mihomo\n\
             Exec={}\n\
             Icon=kaze\n\
             Terminal=false\n\
             Hidden=false\n\
             X-GNOME-Autostart-enabled=true\n",
            exec_val
        );
        std::fs::write(&path, content).context("写入 Linux 开机自启配置失败")?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        let path = macos_plist_path()?;
        if !enable {
            match std::fs::remove_file(&path) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(e).context("移除 macOS LaunchAgent 失败"),
            }
        }
        let exe = std::env::current_exe().context("无法获取当前客户端路径")?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).context("创建 LaunchAgents 目录失败")?;
        }
        let args_xml = if let Some(bundle) = extract_macos_app_bundle(&exe) {
            format!(
                "        <string>/usr/bin/open</string>\n        <string>-a</string>\n        <string>{}</string>",
                xml_escape(&bundle.to_string_lossy())
            )
        } else {
            format!(
                "        <string>{}</string>",
                xml_escape(&exe.to_string_lossy())
            )
        };
        let plist = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\">\n\
             <dict>\n\
                 <key>Label</key>\n\
                 <string>io.kaze.mihomo</string>\n\
                 <key>ProgramArguments</key>\n\
                 <array>\n\
             {}\n\
                 </array>\n\
                 <key>RunAtLoad</key>\n\
                 <true/>\n\
                 <key>KeepAlive</key>\n\
                 <false/>\n\
                 <key>ProcessType</key>\n\
                 <string>Interactive</string>\n\
             </dict>\n\
             </plist>\n",
            args_xml
        );
        std::fs::write(&path, plist).context("写入 macOS 开机自启 LaunchAgent 失败")?;
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        if !enable {
            win_reg::delete_run_value(win_reg::RUN_VALUE)?;
            let _ = win_reg::delete_run_value(win_reg::RUN_LEGACY_VALUE);
            if is_enabled() {
                return Err(anyhow!("关闭 Windows 开机自启失败"));
            }
            return Ok(());
        }
        let exe = std::env::current_exe().context("无法获取当前客户端路径")?;
        let exe_str = exe.to_string_lossy();
        let clean_exe = if let Some(rest) = exe_str.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{}", rest)
        } else if let Some(rest) = exe_str.strip_prefix(r"\\?\") {
            rest.to_string()
        } else {
            exe_str.to_string()
        };
        if clean_exe.contains('"') || clean_exe.contains('\n') || clean_exe.contains('\r') {
            return Err(anyhow!("客户端路径包含非法字符，无法写入注册表"));
        }
        let value = format!("\"{}\"", clean_exe);
        win_reg::write_run_value(win_reg::RUN_VALUE, &value)?;
        win_reg::clear_startup_approved(win_reg::RUN_VALUE);
        let _ = win_reg::delete_run_value(win_reg::RUN_LEGACY_VALUE);
        win_reg::clear_startup_approved(win_reg::RUN_LEGACY_VALUE);
        Ok(())
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = enable;
        Err(anyhow!("当前操作系统暂不支持开机自启"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_exec_and_state_helpers_work() {
        assert_eq!(escape_desktop_exec("/usr/bin/kaze"), "/usr/bin/kaze");
        assert_eq!(
            escape_desktop_exec("/opt/My Apps/Mihomo.AppImage"),
            "\"/opt/My Apps/Mihomo.AppImage\""
        );
        assert!(desktop_entry_is_active(
            "[Desktop Entry]\nX-GNOME-Autostart-enabled=true\n"
        ));
        assert!(!desktop_entry_is_active(
            "[Desktop Entry]\nX-GNOME-Autostart-enabled=false\n"
        ));
        assert!(!desktop_entry_is_active("[Desktop Entry]\nHidden=true\n"));
        assert!(desktop_entry_matches_exec(
            "[Desktop Entry]\nExec=/usr/bin/kaze\nX-GNOME-Autostart-enabled=true\n",
            "/usr/bin/kaze"
        ));
        assert!(!desktop_entry_matches_exec(
            "[Desktop Entry]\nExec=/old/path/kaze\nX-GNOME-Autostart-enabled=true\n",
            "/usr/bin/kaze"
        ));
    }

    #[test]
    fn windows_run_target_matching_normalizes_quotes_case_and_verbatim() {
        let exe = Path::new(r"C:\Users\Alice\AppData\Local\Mio\kaze.exe");
        assert!(windows_run_value_matches_exe(
            r#""C:\Users\Alice\AppData\Local\Mio\kaze.exe""#,
            exe
        ));
        assert!(windows_run_value_matches_exe(
            r"\\?\c:\users\alice\appdata\local\mio\kaze.exe",
            exe
        ));
        assert!(!windows_run_value_matches_exe(
            r#""C:\Program Files\Mio\kaze.exe""#,
            exe
        ));
    }

    #[test]
    fn macos_bundle_and_xml_escape_work() {
        assert_eq!(
            extract_macos_app_bundle(Path::new("/Applications/Mihomo.app/Contents/MacOS/kaze")),
            Some(PathBuf::from("/Applications/Mihomo.app"))
        );
        assert_eq!(
            extract_macos_app_bundle(Path::new("/usr/local/bin/kaze")),
            None
        );
        assert_eq!(xml_escape("A & B <C>"), "A &amp; B &lt;C&gt;");
    }
}
