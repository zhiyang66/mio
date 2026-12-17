use anyhow::{anyhow, Context, Result};
use kaze_core::store;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(target_os = "windows")]
#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(
        hwnd: *mut std::ffi::c_void,
        lp_operation: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show_cmd: i32,
    ) -> isize;
}

pub fn open_external_target(target: &str) -> Result<()> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("打开目标不能为空"));
    }
    let is_http = trimmed.starts_with("https://") || trimmed.starts_with("http://");
    let is_local = Path::new(trimmed).exists();
    let is_hotspot_settings = cfg!(windows) && trimmed == "ms-settings:network-mobilehotspot";
    if !is_http && !is_local && !is_hotspot_settings {
        return Err(anyhow!("不支持的打开目标或文件不存在: {}", trimmed));
    }

    #[cfg(target_os = "linux")]
    {
        Command::new("xdg-open")
            .arg(trimmed)
            .spawn()
            .with_context(|| format!("无法打开: {}", trimmed))?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(trimmed)
            .spawn()
            .with_context(|| format!("无法打开: {}", trimmed))?;
    }
    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        let to_wide = |s: &str| -> Vec<u16> {
            OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
        };
        let op = to_wide("open");
        let file = to_wide(trimmed);
        let rc = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1, // SW_SHOWNORMAL
            )
        };
        if rc <= 32 {
            return Err(anyhow!(
                "无法打开目标 (ShellExecuteW code {}): {}",
                rc,
                trimmed
            ));
        }
    }
    Ok(())
}

#[allow(dead_code)]
pub enum InstallPlan {
    Relaunch { program: PathBuf, args: Vec<String> },
    ExitForInstaller(String),
    OpenedFallback(String),
}

fn is_allowed_installer_ext(ext: &str) -> bool {
    matches!(ext, "deb" | "rpm" | "appimage" | "dmg" | "exe" | "msi")
}

fn validate_downloaded_installer_path(file_path: &str) -> Result<PathBuf> {
    let trimmed = file_path.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("安装包路径不能为空"));
    }
    let raw = PathBuf::from(trimmed);
    if !raw.is_file() {
        return Err(anyhow!("安装包文件不存在: {}", trimmed));
    }
    let canonical = fs::canonicalize(&raw).context("无法解析安装包真实路径")?;
    let ext = canonical
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default();
    if !is_allowed_installer_ext(&ext) {
        return Err(anyhow!("不支持自动安装的包类型: .{}", ext));
    }

    let mut allowed_roots: Vec<PathBuf> = Vec::new();
    if let Some(dl) = dirs::download_dir() {
        if let Ok(c) = fs::canonicalize(dl) {
            allowed_roots.push(c);
        }
    }
    let updates_dir = store::app_data_dir().join("updates");
    if let Ok(c) = fs::canonicalize(&updates_dir) {
        allowed_roots.push(c);
    }

    if !allowed_roots.iter().any(|root| canonical.starts_with(root)) {
        return Err(anyhow!(
            "仅允许自动安装位于下载目录或客户端更新目录中的安装包"
        ));
    }
    Ok(canonical)
}

#[cfg(any(target_os = "windows", test))]
fn strip_windows_verbatim_prefix(path_str: &str) -> String {
    if let Some(rest) = path_str.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{}", rest)
    } else if let Some(rest) = path_str.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        path_str.to_string()
    }
}

#[cfg(any(target_os = "windows", test))]
fn ps_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

#[cfg(any(target_os = "windows", test))]
fn build_windows_silent_update_script(
    pid: u32,
    installer_path: &str,
    ext: &str,
    relaunch_exe: &str,
) -> String {
    let installer_q = ps_single_quote(installer_path);
    let relaunch_q = ps_single_quote(relaunch_exe);
    let run_stmt = if ext == "msi" {
        r#"$proc = Start-Process -FilePath 'msiexec.exe' -ArgumentList ('/i "' + $installer + '" /passive /norestart') -Wait -PassThru"#.to_string()
    } else {
        r#"$proc = Start-Process -FilePath $installer -ArgumentList '/S' -Wait -PassThru"#.to_string()
    };
    let relaunch_list = if ext == "msi" {
        r#"    $candidates = @(
      $relaunchExe,
      (Join-Path $env:ProgramFiles 'Mio\kaze.exe'),
      (Join-Path $env:ProgramFiles 'Mio\Mio.exe'),
      (Join-Path $env:LOCALAPPDATA 'Mio\kaze.exe'),
      (Join-Path $env:LOCALAPPDATA 'Mio\Mio.exe')
    )"#
    } else {
        // NSIS per-user installs into %LOCALAPPDATA%\Mio\; check it first if previous install was under Program Files
        r#"    $candidates = @(
      (Join-Path $env:LOCALAPPDATA 'Mio\kaze.exe'),
      (Join-Path $env:LOCALAPPDATA 'Mio\Mio.exe'),
      $relaunchExe,
      (Join-Path $env:ProgramFiles 'Mio\kaze.exe'),
      (Join-Path $env:ProgramFiles 'Mio\Mio.exe')
    )"#
    };
    format!(
        r#"$ErrorActionPreference = 'SilentlyContinue'
$targetPid = {pid}
$installer = {installer_q}
$relaunchExe = {relaunch_q}
try {{
  for ($i = 0; $i -lt 40; $i++) {{
    if (-not (Get-Process -Id $targetPid -ErrorAction SilentlyContinue)) {{ break }}
    Start-Sleep -Milliseconds 500
  }}
  Start-Sleep -Milliseconds 800
  {run_stmt}
  $code = if ($proc) {{ $proc.ExitCode }} else {{ -1 }}
  if ($code -eq 0 -or $code -eq 3010) {{
{relaunch_list}
    foreach ($cand in $candidates) {{
      if ($cand -and (Test-Path -LiteralPath $cand)) {{
        Start-Process -FilePath $cand
        break
      }}
    }}
  }} elseif ($code -ne 1602 -and $code -ne 1223 -and $code -ne 2) {{
    Start-Process -FilePath $installer
  }}
}} finally {{
  if ($MyInvocation.MyCommand.Path) {{
    Remove-Item -LiteralPath $MyInvocation.MyCommand.Path -Force -ErrorAction SilentlyContinue
  }}
}}
"#,
        pid = pid,
        installer_q = installer_q,
        relaunch_q = relaunch_q,
        run_stmt = run_stmt,
        relaunch_list = relaunch_list,
    )
}

#[cfg(any(target_os = "macos", test))]
fn shell_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn install_downloaded_update(file_path: &str) -> Result<InstallPlan> {
    let canonical = validate_downloaded_installer_path(file_path)?;
    let ext = canonical
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default();

    #[cfg(target_os = "linux")]
    {
        match ext.as_str() {
            "deb" => {
                let script = concat!(
                    "set -e; ",
                    "export PATH=\"/usr/sbin:/sbin:/usr/bin:/bin:$PATH\"; ",
                    "GETCAP=\"$(command -v getcap 2>/dev/null || true)\"; ",
                    "for c in /usr/sbin/getcap /sbin/getcap /usr/bin/getcap; do [ -z \"$GETCAP\" ] && [ -x \"$c\" ] && GETCAP=\"$c\"; done; ",
                    "SETCAP=\"$(command -v setcap 2>/dev/null || true)\"; ",
                    "for c in /usr/sbin/setcap /sbin/setcap /usr/bin/setcap; do [ -z \"$SETCAP\" ] && [ -x \"$c\" ] && SETCAP=\"$c\"; done; ",
                    "HAD_CAP=0; ",
                    "if [ -n \"$GETCAP\" ] && \"$GETCAP\" /usr/bin/mihomo 2>/dev/null | grep -q cap_net_admin; then HAD_CAP=1; fi; ",
                    "if [ -f /etc/polkit-1/rules.d/49-mihomo-tun-resolved.rules ] || [ -f /etc/mio-tun-authorized ]; then HAD_CAP=1; fi; ",
                    "if dpkg -s mihomo >/dev/null 2>&1; then dpkg --remove --force-depends mihomo 2>/dev/null || true; fi; ",
                    "DEBIAN_FRONTEND=noninteractive apt-get install -y --reinstall -- \"$1\"; ",
                    "if [ \"$HAD_CAP\" = \"1\" ] && [ -f /usr/bin/mihomo ] && [ -n \"$SETCAP\" ]; then ",
                    "\"$SETCAP\" cap_net_admin,cap_net_bind_service=+ep /usr/bin/mihomo || true; ",
                    "fi; ",
                    "update-desktop-database /usr/share/applications 2>/dev/null || true; ",
                    "gtk-update-icon-cache -f /usr/share/icons/hicolor 2>/dev/null || true"
                );
                let out = Command::new("pkexec")
                    .args(["bash", "-c", script, "_"])
                    .arg(&canonical)
                    .output()
                    .context("调用系统提权窗口 (pkexec) 失败，请手动打开安装包")?;
                if !out.status.success() {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    let detail = if !stderr.is_empty() { stderr } else { stdout };
                    if detail.contains("dismissed")
                        || detail.contains("Not authorized")
                        || out.status.code() == Some(126)
                    {
                        return Err(anyhow!("已取消管理员授权，安装包仍已保留在更新缓存目录"));
                    }
                    return Err(anyhow!("安装 .deb 失败: {}", detail));
                }
                let relaunch = if Path::new("/usr/bin/kaze").is_file() {
                    PathBuf::from("/usr/bin/kaze")
                } else {
                    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("/usr/bin/kaze"))
                };
                return Ok(InstallPlan::Relaunch {
                    program: relaunch,
                    args: Vec::new(),
                });
            }
            "rpm" => {
                let script = concat!(
                    "set -e; ",
                    "export PATH=\"/usr/sbin:/sbin:/usr/bin:/bin:$PATH\"; ",
                    "GETCAP=\"$(command -v getcap 2>/dev/null || true)\"; ",
                    "for c in /usr/sbin/getcap /sbin/getcap /usr/bin/getcap; do [ -z \"$GETCAP\" ] && [ -x \"$c\" ] && GETCAP=\"$c\"; done; ",
                    "SETCAP=\"$(command -v setcap 2>/dev/null || true)\"; ",
                    "for c in /usr/sbin/setcap /sbin/setcap /usr/bin/setcap; do [ -z \"$SETCAP\" ] && [ -x \"$c\" ] && SETCAP=\"$c\"; done; ",
                    "HAD_CAP=0; ",
                    "if [ -n \"$GETCAP\" ] && \"$GETCAP\" /usr/bin/mihomo 2>/dev/null | grep -q cap_net_admin; then HAD_CAP=1; fi; ",
                    "if [ -f /etc/polkit-1/rules.d/49-mihomo-tun-resolved.rules ] || [ -f /etc/mio-tun-authorized ]; then HAD_CAP=1; fi; ",
                    "if rpm -q Mihomo >/dev/null 2>&1; then rpm -e --nodeps Mihomo 2>/dev/null || true; fi; ",
                    "if rpm -q mihomo >/dev/null 2>&1; then rpm -e --nodeps mihomo 2>/dev/null || true; fi; ",
                    "if command -v dnf >/dev/null 2>&1; then dnf install -y -- \"$1\"; else rpm -Uvh --replacepkgs -- \"$1\"; fi; ",
                    "if [ \"$HAD_CAP\" = \"1\" ] && [ -f /usr/bin/mihomo ] && [ -n \"$SETCAP\" ]; then ",
                    "\"$SETCAP\" cap_net_admin,cap_net_bind_service=+ep /usr/bin/mihomo || true; ",
                    "fi; ",
                    "update-desktop-database /usr/share/applications 2>/dev/null || true"
                );
                let out = Command::new("pkexec")
                    .args(["bash", "-c", script, "_"])
                    .arg(&canonical)
                    .output()
                    .context("调用系统提权窗口 (pkexec) 失败")?;
                if !out.status.success() {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    let detail = if !stderr.is_empty() { stderr } else { stdout };
                    if detail.contains("dismissed")
                        || detail.contains("Not authorized")
                        || out.status.code() == Some(126)
                    {
                        return Err(anyhow!("已取消管理员授权，安装包仍已保留在更新缓存目录"));
                    }
                    return Err(anyhow!("安装 .rpm 失败: {}", detail));
                }
                let relaunch = if Path::new("/usr/bin/kaze").is_file() {
                    PathBuf::from("/usr/bin/kaze")
                } else {
                    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("/usr/bin/kaze"))
                };
                return Ok(InstallPlan::Relaunch {
                    program: relaunch,
                    args: Vec::new(),
                });
            }
            "appimage" => {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&canonical, fs::Permissions::from_mode(0o755));
                if let Ok(cur_ai) = std::env::var("APPIMAGE") {
                    let cur_path = PathBuf::from(cur_ai.trim());
                    if cur_path.is_file() {
                        if let Some(parent) = cur_path.parent() {
                            let staged = parent.join(format!(
                                ".{}.new",
                                cur_path
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("Mio.AppImage")
                            ));
                            if fs::copy(&canonical, &staged).is_ok() {
                                let _ = fs::set_permissions(
                                    &staged,
                                    fs::Permissions::from_mode(0o755),
                                );
                                if fs::rename(&staged, &cur_path).is_ok() {
                                    return Ok(InstallPlan::Relaunch {
                                        program: cur_path,
                                        args: Vec::new(),
                                    });
                                }
                                let _ = fs::remove_file(&staged);
                            }
                        }
                    }
                }
                return Ok(InstallPlan::Relaunch {
                    program: canonical,
                    args: Vec::new(),
                });
            }
            _ => {
                open_external_target(&canonical.display().to_string())?;
                return Ok(InstallPlan::OpenedFallback(
                    "已使用系统默认程序打开安装包".to_string(),
                ));
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        if ext == "dmg" {
            let mount_dir =
                std::env::temp_dir().join(format!("kaze-dmg-{}", uuid::Uuid::new_v4()));
            let _ = fs::create_dir_all(&mount_dir);
            let attached = Command::new("hdiutil")
                .args(["attach", "-nobrowse", "-readonly", "-mountpoint"])
                .arg(&mount_dir)
                .arg(&canonical)
                .output();

            let Ok(attach_out) = attached else {
                let _ = fs::remove_dir_all(&mount_dir);
                open_external_target(&canonical.display().to_string())?;
                return Ok(InstallPlan::OpenedFallback(
                    "已打开 DMG 镜像，请拖入「应用程序」目录完成更新".to_string(),
                ));
            };
            if !attach_out.status.success() {
                let _ = fs::remove_dir_all(&mount_dir);
                open_external_target(&canonical.display().to_string())?;
                return Ok(InstallPlan::OpenedFallback(
                    "已打开 DMG 镜像，请拖入「应用程序」目录完成更新".to_string(),
                ));
            }

            let found_app = fs::read_dir(&mount_dir).ok().and_then(|rd| {
                rd.flatten()
                    .map(|e| e.path())
                    .find(|p| p.extension().and_then(|e| e.to_str()) == Some("app"))
            });

            let Some(src_app) = found_app else {
                let _ = Command::new("hdiutil")
                    .args(["detach", "-force"])
                    .arg(&mount_dir)
                    .status();
                let _ = fs::remove_dir_all(&mount_dir);
                open_external_target(&canonical.display().to_string())?;
                return Ok(InstallPlan::OpenedFallback(
                    "已打开 DMG 镜像，请拖入「应用程序」目录完成更新".to_string(),
                ));
            };

            let app_name = src_app
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Mio.app")
                .to_string();
            let target_app = std::env::current_exe()
                .ok()
                .and_then(|exe| {
                    let s = exe.to_string_lossy().to_string();
                    s.find(".app/Contents/MacOS/")
                        .map(|i| PathBuf::from(&s[..i + 4]))
                })
                .filter(|p| {
                    p.starts_with("/Applications")
                        || dirs::home_dir()
                            .map(|h| p.starts_with(h.join("Applications")))
                            .unwrap_or(false)
                })
                .unwrap_or_else(|| PathBuf::from("/Applications").join(&app_name));

            let staging = target_app.with_extension("app.updating");
            let backup = target_app.with_extension("app.backup");
            let _ = fs::remove_dir_all(&staging);
            let _ = fs::remove_dir_all(&backup);
            let mut installed = false;
            let direct_copy = Command::new("ditto")
                .arg(&src_app)
                .arg(&staging)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if direct_copy {
                let had_target = target_app.exists();
                let backed_up = !had_target || fs::rename(&target_app, &backup).is_ok();
                if backed_up {
                    if fs::rename(&staging, &target_app).is_ok() {
                        let _ = fs::remove_dir_all(&backup);
                        let _ = Command::new("xattr")
                            .args(["-dr", "com.apple.quarantine"])
                            .arg(&target_app)
                            .status();
                        installed = true;
                    } else {
                        if had_target && backup.exists() {
                            let _ = fs::rename(&backup, &target_app);
                        }
                        let _ = fs::remove_dir_all(&staging);
                    }
                } else {
                    let _ = fs::remove_dir_all(&staging);
                }
            } else {
                let _ = fs::remove_dir_all(&staging);
            }

            if !installed {
                let sh_cmd = format!(
                    "set -e; rm -rf {stg} && ditto {src} {stg} && rm -rf {dst} && mv {stg} {dst} && (xattr -dr com.apple.quarantine {dst} 2>/dev/null || true)",
                    src = shell_single_quote(&src_app.to_string_lossy()),
                    dst = shell_single_quote(&target_app.to_string_lossy()),
                    stg = shell_single_quote(&staging.to_string_lossy()),
                );
                let escaped_as = sh_cmd.replace('\\', "\\\\").replace('"', "\\\"");
                let script = format!(
                    "do shell script \"{}\" with administrator privileges",
                    escaped_as
                );
                let res = Command::new("osascript").args(["-e", &script]).output();
                if matches!(res, Ok(ref o) if o.status.success()) {
                    installed = true;
                }
            }

            let _ = Command::new("hdiutil")
                .args(["detach", "-force"])
                .arg(&mount_dir)
                .status();
            let _ = fs::remove_dir_all(&mount_dir);

            if installed {
                return Ok(InstallPlan::Relaunch {
                    program: PathBuf::from("/usr/bin/open"),
                    args: vec!["-n".to_string(), target_app.to_string_lossy().to_string()],
                });
            }
            return Err(anyhow!(
                "已取消管理员授权或替换应用程序失败，安装包仍保留在更新缓存目录"
            ));
        }
        open_external_target(&canonical.display().to_string())?;
        return Ok(InstallPlan::OpenedFallback("已打开安装包".to_string()));
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x00000200;

        if !matches!(ext.as_str(), "exe" | "msi") {
            return Err(anyhow!("Windows 不支持自动安装 .{} 类型文件", ext));
        }

        let path_str = strip_windows_verbatim_prefix(&canonical.to_string_lossy());
        let relaunch_exe = std::env::current_exe()
            .ok()
            .map(|p| strip_windows_verbatim_prefix(&p.to_string_lossy()))
            .unwrap_or_default();
        let script_content =
            build_windows_silent_update_script(std::process::id(), &path_str, &ext, &relaunch_exe);
        let script_path =
            std::env::temp_dir().join(format!("mio-silent-update-{}.ps1", uuid::Uuid::new_v4()));
        let mut bom_bytes = vec![0xEF, 0xBB, 0xBF];
        bom_bytes.extend_from_slice(script_content.as_bytes());
        fs::write(&script_path, bom_bytes).context("写入 Windows 静默更新脚本失败")?;

        let ps_exe = std::env::var("SystemRoot")
            .ok()
            .map(|root| {
                PathBuf::from(root)
                    .join("System32")
                    .join("WindowsPowerShell")
                    .join("v1.0")
                    .join("powershell.exe")
            })
            .filter(|p| p.is_file())
            .unwrap_or_else(|| PathBuf::from("powershell.exe"));

        let spawned = Command::new(&ps_exe)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
            ])
            .arg(&script_path)
            .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();

        if spawned.is_err() {
            let _ = fs::remove_file(&script_path);
            open_external_target(&path_str)?;
            return Ok(InstallPlan::ExitForInstaller(
                "已打开系统安装向导，客户端即将退出，请按提示完成覆盖安装...".to_string(),
            ));
        }
        return Ok(InstallPlan::ExitForInstaller(
            "正在后台静默安装更新，完成后将自动重启客户端...".to_string(),
        ));
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        open_external_target(&canonical.display().to_string())?;
        Ok(InstallPlan::OpenedFallback("已打开安装包".to_string()))
    }
}

pub fn open_file_folder(file_path: &str) -> Result<()> {
    let p = PathBuf::from(file_path.trim());
    let dir = if p.is_dir() {
        p
    } else {
        p.parent()
            .filter(|d| d.is_dir())
            .map(|d| d.to_path_buf())
            .ok_or_else(|| anyhow!("目标目录不存在"))?
    };
    open_external_target(&dir.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installer_validation_and_shell_quoting_are_safe() {
        assert_eq!(
            shell_single_quote("/Applications/Mihomo's.app"),
            "'/Applications/Mihomo'\\''s.app'"
        );
        assert!(validate_downloaded_installer_path("/etc/passwd").is_err());
        assert!(validate_downloaded_installer_path("").is_err());
        assert!(is_allowed_installer_ext("deb"));
        assert!(is_allowed_installer_ext("dmg"));
        assert!(is_allowed_installer_ext("exe"));
        assert!(!is_allowed_installer_ext("sh"));
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\C:\Users\me\Downloads\Mio.exe"),
            r"C:\Users\me\Downloads\Mio.exe"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\UNC\server\share\Mio.msi"),
            r"\\server\share\Mio.msi"
        );
        let nsis = build_windows_silent_update_script(
            4242,
            r"C:\Users\O'Brien\AppData\Local\Mio\updates\Mio_1.2.2_x64-setup.exe",
            "exe",
            r"C:\Users\O'Brien\AppData\Local\Mio\kaze.exe",
        );
        assert!(nsis.contains("$targetPid = 4242"));
        assert!(nsis.contains("O''Brien"));
        assert!(nsis.contains("'/S'"));
        let msi = build_windows_silent_update_script(
            4242,
            r"C:\Updates\Mio.msi",
            "msi",
            r"C:\Program Files\Mio\kaze.exe",
        );
        assert!(msi.contains("msiexec.exe"));
        assert!(msi.contains("/passive /norestart"));
    }
}
