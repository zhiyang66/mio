use kaze_core::models::TunPermissionInfo;
use anyhow::{anyhow, Result};
use std::path::Path;
use std::process::Command;

pub fn apply_system_proxy(enable: bool, port: u16, bypass: &[String]) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        apply_linux_proxy(enable, port, bypass)
    }

    #[cfg(target_os = "macos")]
    {
        apply_macos_proxy(enable, port, bypass)
    }

    #[cfg(target_os = "windows")]
    {
        apply_windows_proxy(enable, port, bypass)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = (enable, port, bypass);
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn apply_linux_proxy(enable: bool, port: u16, bypass: &[String]) -> Result<()> {
    let has_gsettings = Command::new("which")
        .arg("gsettings")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    if has_gsettings {
        if enable {
            let port_str = port.to_string();
            let _ = Command::new("gsettings")
                .args(["set", "org.gnome.system.proxy", "mode", "manual"])
                .status();
            for proto in ["http", "https", "socks"] {
                let schema = format!("org.gnome.system.proxy.{}", proto);
                let _ = Command::new("gsettings")
                    .args(["set", &schema, "host", "127.0.0.1"])
                    .status();
                let _ = Command::new("gsettings")
                    .args(["set", &schema, "port", &port_str])
                    .status();
            }
            if !bypass.is_empty() {
                let formatted = bypass
                    .iter()
                    .map(|b| format!("'{}'", b.replace('\'', "")))
                    .collect::<Vec<_>>()
                    .join(", ");
                let list_val = format!("[{}]", formatted);
                let _ = Command::new("gsettings")
                    .args(["set", "org.gnome.system.proxy", "ignore-hosts", &list_val])
                    .status();
            }
        } else {
            let _ = Command::new("gsettings")
                .args(["set", "org.gnome.system.proxy", "mode", "none"])
                .status();
        }
    }

    // Also configure KDE Plasma system proxy when kwriteconfig6/5 is available
    let kwrite = find_linux_tool(&[
        "/usr/bin/kwriteconfig6",
        "/usr/bin/kwriteconfig5",
        "/bin/kwriteconfig6",
        "/bin/kwriteconfig5",
    ]);
    if let Some(kw) = kwrite {
        let proxy_url = format!("http://127.0.0.1:{}", port);
        let socks_url = format!("socks://127.0.0.1:{}", port);
        let mode_val = if enable { "1" } else { "0" };
        let _ = Command::new(&kw)
            .args([
                "--file",
                "kioslaverc",
                "--group",
                "Proxy Settings",
                "--key",
                "ProxyType",
                mode_val,
            ])
            .status();
        if enable {
            for (k, v) in [
                ("httpProxy", proxy_url.as_str()),
                ("httpsProxy", proxy_url.as_str()),
                ("socksProxy", socks_url.as_str()),
            ] {
                let _ = Command::new(&kw)
                    .args([
                        "--file",
                        "kioslaverc",
                        "--group",
                        "Proxy Settings",
                        "--key",
                        k,
                        v,
                    ])
                    .status();
            }
            if !bypass.is_empty() {
                let _ = Command::new(&kw)
                    .args([
                        "--file",
                        "kioslaverc",
                        "--group",
                        "Proxy Settings",
                        "--key",
                        "NoProxyFor",
                        &bypass.join(","),
                    ])
                    .status();
            }
        }
        let _ = Command::new("dbus-send")
            .args([
                "--type=signal",
                "/KIO/Scheduler",
                "org.kde.KIO.Scheduler.reparseSlaveConfiguration",
                "string:",
            ])
            .status();
    }

    Ok(())
}

#[cfg(target_os = "macos")]
fn apply_macos_proxy(enable: bool, port: u16, bypass: &[String]) -> Result<()> {
    let out = Command::new("networksetup")
        .arg("-listallnetworkservices")
        .output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let port_str = port.to_string();

    for line in text.lines().skip(1) {
        let svc = line.trim();
        if svc.is_empty() || svc.starts_with('*') {
            continue;
        }
        if enable {
            let _ = Command::new("networksetup")
                .args(["-setwebproxy", svc, "127.0.0.1", &port_str])
                .status();
            let _ = Command::new("networksetup")
                .args(["-setsecurewebproxy", svc, "127.0.0.1", &port_str])
                .status();
            let _ = Command::new("networksetup")
                .args(["-setsocksfirewallproxy", svc, "127.0.0.1", &port_str])
                .status();
            if !bypass.is_empty() {
                let mut args = vec!["-setproxybypassdomains".to_string(), svc.to_string()];
                args.extend(bypass.iter().cloned());
                let _ = Command::new("networksetup").args(args).status();
            }
        } else {
            let _ = Command::new("networksetup")
                .args(["-setwebproxystate", svc, "off"])
                .status();
            let _ = Command::new("networksetup")
                .args(["-setsecurewebproxystate", svc, "off"])
                .status();
            let _ = Command::new("networksetup")
                .args(["-setsocksfirewallproxystate", svc, "off"])
                .status();
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
#[link(name = "wininet")]
extern "system" {
    fn InternetSetOptionW(
        h_internet: *mut std::ffi::c_void,
        dw_option: u32,
        lp_buffer: *mut std::ffi::c_void,
        dw_buffer_length: u32,
    ) -> i32;
}

#[cfg(target_os = "windows")]
#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> *mut std::ffi::c_void;
    fn CloseHandle(h_object: *mut std::ffi::c_void) -> i32;
}

#[cfg(target_os = "windows")]
#[link(name = "advapi32")]
extern "system" {
    fn OpenProcessToken(
        process_handle: *mut std::ffi::c_void,
        desired_access: u32,
        token_handle: *mut *mut std::ffi::c_void,
    ) -> i32;
    fn GetTokenInformation(
        token_handle: *mut std::ffi::c_void,
        token_information_class: u32,
        token_information: *mut std::ffi::c_void,
        token_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
}

#[cfg(target_os = "windows")]
fn is_windows_elevated() -> bool {
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_ELEVATION_CLASS: u32 = 20;
    unsafe {
        let mut token: *mut std::ffi::c_void = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elevation: u32 = 0;
        let mut ret_len: u32 = 0;
        let ok = GetTokenInformation(
            token,
            TOKEN_ELEVATION_CLASS,
            (&mut elevation as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
            &mut ret_len,
        );
        CloseHandle(token);
        ok != 0 && elevation != 0
    }
}

#[cfg(target_os = "windows")]
fn win_silent_cmd(prog: &str) -> Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let mut cmd = Command::new(prog);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(target_os = "windows")]
fn cidr_to_wininet_patterns(entry: &str) -> Vec<String> {
    let trimmed = entry.trim();
    match trimmed {
        "127.0.0.0/8" => vec!["127.*".to_string()],
        "10.0.0.0/8" => vec!["10.*".to_string()],
        "192.168.0.0/16" => vec!["192.168.*".to_string()],
        "172.16.0.0/12" => (16..=31).map(|n| format!("172.{}.*", n)).collect(),
        _ => {
            if let Some(prefix) = trimmed.strip_suffix(".0.0.0/8") {
                vec![format!("{}.*", prefix)]
            } else if let Some(prefix) = trimmed.strip_suffix(".0.0/16") {
                vec![format!("{}.*", prefix)]
            } else if let Some(prefix) = trimmed.strip_suffix(".0/24") {
                vec![format!("{}.*", prefix)]
            } else {
                vec![trimmed.to_string()]
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn apply_windows_proxy(enable: bool, port: u16, bypass: &[String]) -> Result<()> {
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    if enable {
        let server = format!("127.0.0.1:{}", port);
        let mut items: Vec<String> = Vec::new();
        for entry in bypass {
            for pat in cidr_to_wininet_patterns(entry) {
                if !pat.is_empty() && !items.iter().any(|x| x.eq_ignore_ascii_case(&pat)) {
                    items.push(pat);
                }
            }
        }
        if !items.iter().any(|x| x.eq_ignore_ascii_case("<local>")) {
            items.push("<local>".to_string());
        }
        let override_str = items.join(";");
        let s1 = win_silent_cmd("reg")
            .args(["add", key, "/v", "ProxyEnable", "/t", "REG_DWORD", "/d", "1", "/f"])
            .status()?;
        let s2 = win_silent_cmd("reg")
            .args(["add", key, "/v", "ProxyServer", "/t", "REG_SZ", "/d", &server, "/f"])
            .status()?;
        let s3 = win_silent_cmd("reg")
            .args(["add", key, "/v", "ProxyOverride", "/t", "REG_SZ", "/d", &override_str, "/f"])
            .status()?;
        if !s1.success() || !s2.success() || !s3.success() {
            return Err(anyhow!("写入 Windows 系统代理注册表失败"));
        }
    } else {
        let s = win_silent_cmd("reg")
            .args(["add", key, "/v", "ProxyEnable", "/t", "REG_DWORD", "/d", "0", "/f"])
            .status()?;
        if !s.success() {
            return Err(anyhow!("关闭 Windows 系统代理注册表失败"));
        }
    }
    // Notify WinINet directly via wininet.dll (0ms, no PowerShell/csc.exe overhead)
    unsafe {
        const INTERNET_OPTION_SETTINGS_CHANGED: u32 = 39;
        const INTERNET_OPTION_REFRESH: u32 = 37;
        InternetSetOptionW(
            std::ptr::null_mut(),
            INTERNET_OPTION_SETTINGS_CHANGED,
            std::ptr::null_mut(),
            0,
        );
        InternetSetOptionW(
            std::ptr::null_mut(),
            INTERNET_OPTION_REFRESH,
            std::ptr::null_mut(),
            0,
        );
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn find_linux_tool(names: &[&str]) -> Option<String> {
    for candidate in names {
        if Path::new(candidate).is_file() {
            return Some((*candidate).to_string());
        }
    }
    None
}

#[cfg(target_os = "linux")]
const POLKIT_RESOLVED_RULE_PATH: &str = "/etc/polkit-1/rules.d/49-mihomo-tun-resolved.rules";

#[cfg(target_os = "linux")]
fn needs_polkit_resolved_rule() -> bool {
    Path::new("/run/systemd/resolve").exists() && Path::new("/etc/polkit-1/rules.d").is_dir()
}

#[cfg(target_os = "linux")]
fn has_polkit_resolved_permission() -> bool {
    if !needs_polkit_resolved_rule() {
        return true;
    }
    // /etc/polkit-1/rules.d is root:polkitd 0750 on Ubuntu, so non-root Path::is_file() returns EACCES.
    // Query polkitd directly via non-interactive pkcheck to verify real effective authorization.
    if let Some(pkcheck) = find_linux_tool(&["/usr/bin/pkcheck", "/bin/pkcheck"]) {
        let pid = std::process::id().to_string();
        let dns_ok = Command::new(&pkcheck)
            .args([
                "--action-id",
                "org.freedesktop.resolve1.set-dns-servers",
                "--process",
                &pid,
            ])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        let dom_ok = Command::new(&pkcheck)
            .args([
                "--action-id",
                "org.freedesktop.resolve1.set-domains",
                "--process",
                &pid,
            ])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        return dns_ok && dom_ok;
    }
    Path::new(POLKIT_RESOLVED_RULE_PATH).is_file()
}

#[cfg(target_os = "linux")]
fn current_linux_username() -> Option<String> {
    let user = std::env::var("USER")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            Command::new("id")
                .arg("-un")
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .map(|s| s.trim().to_string())
        })?;
    if user
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        Some(user)
    } else {
        None
    }
}

pub fn check_tun_permission(mihomo_bin: Option<&Path>) -> TunPermissionInfo {
    #[cfg(target_os = "linux")]
    {
        let is_root = Command::new("id")
            .arg("-u")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim() == "0")
            .unwrap_or(false);

        if is_root {
            return TunPermissionInfo {
                ready: true,
                platform: "linux".into(),
                message: "已具备 TUN 网络权限".into(),
                hint_command: None,
            };
        }

        let getcap = find_linux_tool(&["/usr/sbin/getcap", "/sbin/getcap", "/usr/bin/getcap"])
            .unwrap_or_else(|| "getcap".to_string());

        let has_cap = mihomo_bin
            .and_then(|p| Command::new(&getcap).arg(p).output().ok())
            .map(|o| String::from_utf8_lossy(&o.stdout).contains("cap_net_admin"))
            .unwrap_or(false);

        let has_resolved_rule = has_polkit_resolved_permission();

        if has_cap && has_resolved_rule {
            TunPermissionInfo {
                ready: true,
                platform: "linux".into(),
                message: "已授权，可直接开启 TUN（免重复弹窗）".into(),
                hint_command: None,
            }
        } else {
            TunPermissionInfo {
                ready: false,
                platform: "linux".into(),
                message: if has_cap && !has_resolved_rule {
                    "需补全 systemd-resolved 免密授权，避免开启 TUN 时连续弹出系统密码框".into()
                } else {
                    "首次开启 TUN 将弹出一次系统授权框，同时配置网卡与 DNS 权限".into()
                },
                hint_command: None,
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let is_root = Command::new("id")
            .arg("-u")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim() == "0")
            .unwrap_or(false);
        let has_suid_root = is_root
            || mihomo_bin
                .and_then(|p| std::fs::metadata(p).ok())
                .map(|m| {
                    use std::os::unix::fs::{MetadataExt, PermissionsExt};
                    m.uid() == 0 && (m.permissions().mode() & 0o4000) != 0
                })
                .unwrap_or(false);
        TunPermissionInfo {
            ready: has_suid_root,
            platform: "macos".into(),
            message: if has_suid_root {
                "已授权，可直接开启 TUN".into()
            } else {
                "首次开启 TUN 将弹出 macOS 管理员授权框".into()
            },
            hint_command: None,
        }
    }

    #[cfg(target_os = "windows")]
    {
        let _ = mihomo_bin;
        let is_admin = is_windows_elevated();
        TunPermissionInfo {
            ready: is_admin,
            platform: "windows".into(),
            message: if is_admin {
                "管理员权限已就绪，可直接开启 TUN".into()
            } else {
                "首次开启 TUN 将弹出 UAC 权限确认框并自动以管理员身份重启".into()
            },
            hint_command: None,
        }
    }
}

/// Automatically triggers the native OS privilege dialog to grant TUN capability to mihomo.
pub fn grant_tun_permission(mihomo_bin: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        let pkexec = find_linux_tool(&["/usr/bin/pkexec", "/bin/pkexec"])
            .ok_or_else(|| anyhow!("系统缺少 pkexec，无法拉起图形授权窗口"))?;
        let setcap = find_linux_tool(&["/usr/sbin/setcap", "/sbin/setcap", "/usr/bin/setcap"])
            .ok_or_else(|| anyhow!("系统缺少 setcap 工具（libcap2-bin）"))?;

        // Under AppImage (read-only /tmp/.mount_* SquashFS) or non-writable mounts, copy the
        // sidecar to our persistent writable managed path before applying setcap.
        let src_str = mihomo_bin.to_string_lossy();
        let is_ro_mount =
            std::env::var("APPIMAGE").is_ok() || src_str.starts_with("/tmp/.mount_");
        let target_bin = if is_ro_mount {
            let managed = kaze_core::mihomo::MihomoManager::managed_binary_path();
            if mihomo_bin != managed.as_path() {
                if let Some(parent) = managed.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                std::fs::copy(mihomo_bin, &managed)
                    .map_err(|e| anyhow!("复制 AppImage 内核至可写目录失败: {}", e))?;
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&managed, std::fs::Permissions::from_mode(0o755));
            }
            managed
        } else {
            mihomo_bin.to_path_buf()
        };

        let bin_str = target_bin.display().to_string();
        let output = if needs_polkit_resolved_rule() {
            let username = current_linux_username().unwrap_or_else(|| "root".to_string());
            let polkit_rule = format!(
                "// Installed by Mihomo Meta Desktop to avoid repeated systemd-resolved password prompts for TUN\n\
polkit.addRule(function(action, subject) {{\n\
    if (subject.local && subject.active && subject.user === \"{user}\" &&\n\
        (action.id === \"org.freedesktop.resolve1.set-dns-servers\" ||\n\
         action.id === \"org.freedesktop.resolve1.set-domains\" ||\n\
         action.id === \"org.freedesktop.resolve1.set-default-route\" ||\n\
         action.id === \"org.freedesktop.resolve1.revert\")) {{\n\
        return polkit.Result.YES;\n\
    }}\n\
}});\n",
                user = username
            );
            let script = format!(
                "set -e\n\"$1\" \"cap_net_admin,cap_net_bind_service=+ep\" \"$2\"\ncat <<'EOF' > \"{rule_path}\"\n{rule}EOF\nchmod 644 \"{rule_path}\"\ntouch /etc/mio-tun-authorized && chmod 644 /etc/mio-tun-authorized\n",
                rule_path = POLKIT_RESOLVED_RULE_PATH,
                rule = polkit_rule
            );
            Command::new(&pkexec)
                .arg("/bin/sh")
                .arg("-c")
                .arg(&script)
                .arg("_")
                .arg(&setcap)
                .arg(&bin_str)
                .output()?
        } else {
            let script = "set -e\n\"$1\" \"cap_net_admin,cap_net_bind_service=+ep\" \"$2\"\ntouch /etc/mio-tun-authorized && chmod 644 /etc/mio-tun-authorized\n";
            Command::new(&pkexec)
                .arg("/bin/sh")
                .arg("-c")
                .arg(script)
                .arg("_")
                .arg(&setcap)
                .arg(&bin_str)
                .output()?
        };

        if !output.status.success() {
            let code = output.status.code().unwrap_or(-1);
            if code == 126 || code == 127 {
                return Err(anyhow!("已取消管理员授权"));
            }
            let err_txt = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(anyhow!(if err_txt.is_empty() {
                "授权未通过，请重试".to_string()
            } else {
                format!("授权失败：{}", err_txt)
            }));
        }

        // Wait briefly for polkitd to reload the newly written rules.d file
        for _ in 0..8 {
            if check_tun_permission(Some(&target_bin)).ready {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(120));
        }

        let final_status = check_tun_permission(Some(&target_bin));
        if !final_status.ready {
            return Err(anyhow!("权限已执行但校验未通过：{}", final_status.message));
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        // Copy bundled binary to writable managed path so we never mutate/invalidate the signed .app bundle.
        // Use single-quoted shell escaping inside AppleScript to prevent any $ / backtick expansion.
        let target_bin = kaze_core::mihomo::MihomoManager::managed_binary_path();
        if let Some(parent) = target_bin.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let sh_quote = |p: &Path| -> String {
            let s = p.display().to_string().replace('\'', "'\\''");
            format!("'{}'", s)
        };
        let shell_cmd = if mihomo_bin != target_bin.as_path() {
            format!(
                "cp -f {} {} && chown root:wheel {} && chmod 4755 {}",
                sh_quote(mihomo_bin),
                sh_quote(&target_bin),
                sh_quote(&target_bin),
                sh_quote(&target_bin),
            )
        } else {
            format!(
                "chown root:wheel {} && chmod 4755 {}",
                sh_quote(&target_bin),
                sh_quote(&target_bin),
            )
        };
        let as_escaped = shell_cmd.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!(
            "do shell script \"{}\" with administrator privileges",
            as_escaped
        );
        let output = Command::new("osascript")
            .args(["-e", &script])
            .output()?;
        if !output.status.success() {
            return Err(anyhow!("已取消 macOS 管理员授权"));
        }
        if !check_tun_permission(Some(&target_bin)).ready {
            return Err(anyhow!("macOS 权限校验未通过，请重试"));
        }
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        let _ = mihomo_bin;
        let exe = std::env::current_exe()?;
        let pid = std::process::id();
        let ps = format!(
            "try {{ Start-Process -FilePath '{}' -ArgumentList '--uac-wait-pid', '{}' -Verb RunAs -ErrorAction Stop }} catch {{ exit 1 }}",
            exe.display().to_string().replace('\'', "''"),
            pid
        );
        let output = win_silent_cmd("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps])
            .output()?;
        if !output.status.success() {
            return Err(anyhow!("已取消 Windows UAC 提权"));
        }
        Ok(())
    }
}
