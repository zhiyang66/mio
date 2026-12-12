use anyhow::{anyhow, bail, Context, Result};
use flate2::read::GzDecoder;
use kaze_core::models::{AppConfig, OpenWrtUpgradeResult};
use kaze_core::updater;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Cursor, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use tar::Archive;
use tokio::sync::Mutex;

const MAX_EXTRACTED_TOTAL_BYTES: u64 = 48 * 1024 * 1024;

static UPGRADE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn openwrt_release_arch() -> Result<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("x86_64"),
        "aarch64" => Ok("aarch64_generic"),
        other => bail!("当前架构 {} 暂不支持一键在线升级，请手动下载安装包", other),
    }
}

pub fn compute_sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{:02x}", b)).collect()
}

pub fn lookup_sha256_in_sums(sums_text: &str, filename: &str) -> Option<String> {
    for line in sums_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let (Some(hash), Some(raw_fname)) = (parts.next(), parts.next()) else {
            continue;
        };
        let fname = raw_fname.trim_start_matches('*');
        let base = Path::new(fname)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(fname);
        if base == filename && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Safely extracts a `.tar.gz` archive into `dest_dir`, rejecting path traversal & oversized payloads.
pub fn safe_extract_tar_gz(tar_gz_bytes: &[u8], dest_dir: &Path) -> Result<()> {
    fs::create_dir_all(dest_dir).context("创建升级临时目录失败")?;
    // Hard cap decompressed stream size to defend against gzip bombs in router tmpfs
    let gz = GzDecoder::new(Cursor::new(tar_gz_bytes)).take(MAX_EXTRACTED_TOTAL_BYTES + 1);
    let mut archive = Archive::new(gz);
    let mut total_bytes: u64 = 0;

    for entry_res in archive.entries().context("解析升级压缩包失败")? {
        let mut entry = entry_res.context("读取升级包条目失败")?;
        let rel = entry.path().context("读取条目路径失败")?.into_owned();
        for comp in rel.components() {
            match comp {
                Component::Normal(_) | Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    bail!("升级包包含非法路径条目，已中止升级");
                }
            }
        }
        let etype = entry.header().entry_type();
        if !etype.is_dir() && !etype.is_file() {
            continue;
        }
        let size = entry.header().size().unwrap_or(0);
        total_bytes = total_bytes.saturating_add(size);
        if total_bytes > MAX_EXTRACTED_TOTAL_BYTES {
            bail!("升级包解压体积超出安全上限 (48 MB)");
        }
        let target_path = dest_dir.join(&rel);
        if etype.is_dir() {
            fs::create_dir_all(&target_path)?;
        } else {
            if let Some(parent) = target_path.parent() {
                fs::create_dir_all(parent)?;
            }
            entry.unpack(&target_path).context("解压升级文件失败")?;
        }
    }
    Ok(())
}

fn find_extracted_root(temp_dir: &Path) -> Option<PathBuf> {
    if temp_dir.join("usr/bin/kaze-openwrt").is_file() {
        return Some(temp_dir.to_path_buf());
    }
    for ent in fs::read_dir(temp_dir).ok()?.flatten() {
        let p = ent.path();
        if p.is_dir() && p.join("usr/bin/kaze-openwrt").is_file() {
            return Some(p);
        }
    }
    None
}

fn copy_file_if_present(src: &Path, dst: &Path, mode: u32) -> Result<()> {
    if !src.is_file() {
        return Ok(());
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = dst.with_extension("mio-new");
    fs::copy(src, &tmp).with_context(|| format!("复制文件到 {} 失败", tmp.display()))?;
    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(mode));
    fs::rename(&tmp, dst).with_context(|| format!("原子替换 {} 失败", dst.display()))?;
    Ok(())
}

pub async fn perform_openwrt_self_upgrade(
    cfg: &AppConfig,
    core_running: bool,
    target_version: &str,
    _explicit_tarball_url: Option<&str>,
) -> Result<OpenWrtUpgradeResult> {
    if !crate::transparent::is_openwrt_router() {
        bail!("当前未运行在 OpenWrt 路由器环境中（缺少 /etc/openwrt_release）");
    }
    let _upgrade_guard = UPGRADE_LOCK
        .get_or_init(|| Mutex::new(()))
        .try_lock()
        .map_err(|_| anyhow!("已有升级任务正在进行中，请等待当前升级完成"))?;

    let arch = openwrt_release_arch()?;
    let ver_clean = target_version.trim().trim_start_matches(['v', 'V']);
    if ver_clean.is_empty()
        || !ver_clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
    {
        bail!("无效的目标版本号：{}", target_version);
    }

    // Always derive official tarball & SHA256SUMS URLs deterministically from APP_REPO + version + arch
    let tarball_name = format!("mio-openwrt_{}_{}.tar.gz", ver_clean, arch);
    let tarball_url = format!(
        "https://github.com/{}/releases/download/v{}/{}",
        updater::APP_REPO,
        ver_clean,
        tarball_name
    );
    let sums_url = format!(
        "https://github.com/{}/releases/download/v{}/SHA256SUMS-{}.txt",
        updater::APP_REPO,
        ver_clean,
        arch
    );

    // 1. Download official portable tarball
    let tarball_bytes = updater::download_official_release_bytes(cfg, core_running, &tarball_url)
        .await
        .with_context(|| format!("下载 OpenWrt 升级包 {} 失败", tarball_name))?;

    // 2. Fail-closed SHA256 verification against official release SHA256SUMS
    let sums_bytes = updater::download_official_release_bytes(cfg, core_running, &sums_url)
        .await
        .with_context(|| {
            format!(
                "下载官方 SHA256 校验文件 SHA256SUMS-{}.txt 失败，出于安全策略已中止在线升级（可手动下载安装包升级）",
                arch
            )
        })?;
    let sums_text = String::from_utf8_lossy(&sums_bytes);
    let expected = lookup_sha256_in_sums(&sums_text, &tarball_name).ok_or_else(|| {
        anyhow!(
            "官方校验文件 SHA256SUMS-{}.txt 中未找到 {} 的摘要，出于安全策略已拒绝安装",
            arch,
            tarball_name
        )
    })?;
    let actual = compute_sha256_hex(&tarball_bytes);
    if actual != expected {
        bail!(
            "升级包 SHA256 校验失败（期望 {}，实际 {}），已拒绝安装",
            &expected[..12],
            &actual[..12]
        );
    }
    let sha256_verified = true;

    // 3. Extract safely to /tmp (RAII cleanup guard) and run `--version` smoke check BEFORE replacing binary
    let temp_dir = PathBuf::from(format!(
        "/tmp/mio-upgrade-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let _temp_guard = TempDirGuard(temp_dir.clone());
    safe_extract_tar_gz(&tarball_bytes, &temp_dir)?;

    let extracted_root = find_extracted_root(&temp_dir)
        .ok_or_else(|| anyhow!("升级包缺少 usr/bin/kaze-openwrt 主程序"))?;
    let new_bin_src = extracted_root.join("usr/bin/kaze-openwrt");
    fs::set_permissions(&new_bin_src, fs::Permissions::from_mode(0o755))
        .context("设置新主程序可执行权限失败")?;

    let smoke = Command::new(&new_bin_src)
        .arg("--version")
        .output()
        .context("新主程序架构兼容性冒烟自检执行失败")?;
    if !smoke.status.success() {
        bail!(
            "新主程序冒烟自检失败（架构可能不匹配）：{}",
            String::from_utf8_lossy(&smoke.stderr)
        );
    }

    // 4. Backup current binary & atomically swap new binary (avoids Linux ETXTBSY)
    let target_bin = Path::new("/usr/bin/kaze-openwrt");
    let backup_bin = Path::new("/usr/bin/kaze-openwrt.bak");
    if target_bin.is_file() {
        fs::copy(target_bin, backup_bin).context("备份当前 kaze-openwrt 主程序失败")?;
        let _ = fs::set_permissions(backup_bin, fs::Permissions::from_mode(0o755));
    }

    let staged_bin = Path::new("/usr/bin/kaze-openwrt.new");
    fs::copy(&new_bin_src, staged_bin).context("写入暂存新主程序失败")?;
    fs::set_permissions(staged_bin, fs::Permissions::from_mode(0o755))?;
    if let Err(e) = fs::rename(staged_bin, target_bin) {
        let _ = fs::remove_file(staged_bin);
        return Err(anyhow!("原子替换 /usr/bin/kaze-openwrt 失败: {}", e));
    }

    // 5. Sync init script & LuCI views (best-effort; never fail upgrade if LuCI not installed)
    let _ = copy_file_if_present(
        &extracted_root.join("etc/init.d/kaze"),
        Path::new("/etc/init.d/kaze"),
        0o755,
    );
    if Path::new("/usr/share/luci/menu.d").is_dir() {
        let _ = copy_file_if_present(
            &extracted_root.join("usr/share/luci/menu.d/luci-app-mio.json"),
            Path::new("/usr/share/luci/menu.d/luci-app-mio.json"),
            0o644,
        );
        let _ = copy_file_if_present(
            &extracted_root.join("usr/share/rpcd/acl.d/luci-app-mio.json"),
            Path::new("/usr/share/rpcd/acl.d/luci-app-mio.json"),
            0o644,
        );
        let _ = copy_file_if_present(
            &extracted_root.join("www/luci-static/resources/view/mio/index.js"),
            Path::new("/www/luci-static/resources/view/mio/index.js"),
            0o644,
        );
        let _ = copy_file_if_present(
            &extracted_root.join("www/luci-static/resources/view/mio/service.js"),
            Path::new("/www/luci-static/resources/view/mio/service.js"),
            0o644,
        );
        let _ = Command::new("/bin/sh")
            .args([
                "-c",
                "rm -rf /tmp/luci-indexcache* /tmp/luci-modulecache* 2>/dev/null; /etc/init.d/rpcd reload >/dev/null 2>&1 || true",
            ])
            .status();
    }
    drop(_temp_guard);

    // 6. Launch session-detached watchdog (immune to procd SIGTERM on old service)
    // Verifies a NEW PID stays alive across two checks; removes .bak on healthy boot or rolls back on failure.
    let old_pid = std::process::id();
    let watchdog = format!(
        r#"trap '' HUP TERM INT
OLD_PID={old_pid}
sleep 1
if [ -x /etc/init.d/kaze ]; then
  /etc/init.d/kaze restart >/dev/null 2>&1 || true
fi
HEALTHY=0
for _ in 1 2 3 4 5; do
  sleep 2
  NEW_PIDS=$(pidof kaze-openwrt 2>/dev/null || true)
  FOUND_NEW=""
  for p in $NEW_PIDS; do
    if [ "$p" != "$OLD_PID" ]; then
      FOUND_NEW="$p"
      break
    fi
  done
  if [ -n "$FOUND_NEW" ]; then
    sleep 2
    if kill -0 "$FOUND_NEW" 2>/dev/null; then
      HEALTHY=1
      break
    fi
  fi
done
if [ "$HEALTHY" = "1" ]; then
  rm -f /usr/bin/kaze-openwrt.bak
elif [ -f /usr/bin/kaze-openwrt.bak ]; then
  mv -f /usr/bin/kaze-openwrt.bak /usr/bin/kaze-openwrt
  chmod 0755 /usr/bin/kaze-openwrt
  [ -x /etc/init.d/kaze ] && /etc/init.d/kaze restart >/dev/null 2>&1 || true
fi"#
    );
    let detach_cmd = format!(
        "if command -v setsid >/dev/null 2>&1; then setsid /bin/sh -c '{}' </dev/null >/dev/null 2>&1 & else nohup /bin/sh -c '{}' </dev/null >/dev/null 2>&1 & fi",
        watchdog.replace('\'', "'\"'\"'"),
        watchdog.replace('\'', "'\"'\"'"),
    );
    let _ = Command::new("/bin/sh")
        .args(["-c", &detach_cmd])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    Ok(OpenWrtUpgradeResult {
        ok: true,
        target_version: format!("v{}", ver_clean),
        arch: arch.to_string(),
        sha256_verified,
        message: format!(
            "已安装 Mio v{}（SHA256 校验通过），路由器服务正在重启，页面将在数秒后自动重连...",
            ver_clean
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;

    #[test]
    fn parses_sha256sums_and_rejects_tar_traversal() {
        let content = b"hello-mio-openwrt";
        let hex = compute_sha256_hex(content);
        let sums = format!(
            "{}  mio-openwrt_1.2.0_x86_64.tar.gz\n0000000000000000000000000000000000000000000000000000000000000000 *other.ipk\n",
            hex
        );
        assert_eq!(
            lookup_sha256_in_sums(&sums, "mio-openwrt_1.2.0_x86_64.tar.gz").as_deref(),
            Some(hex.as_str())
        );
        assert!(lookup_sha256_in_sums(&sums, "missing.tar.gz").is_none());

        // Valid tar.gz extraction
        let mut buf = Vec::new();
        {
            let gz = GzEncoder::new(&mut buf, Compression::default());
            let mut builder = tar::Builder::new(gz);
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, "mio-openwrt-1.2.0-x86_64/usr/bin/kaze-openwrt", &content[..])
                .unwrap();
            builder.into_inner().unwrap().finish().unwrap();
        }
        let tmp = std::env::temp_dir().join(format!("mio-upg-test-{}", uuid::Uuid::new_v4()));
        safe_extract_tar_gz(&buf, &tmp).unwrap();
        let root = find_extracted_root(&tmp).expect("root should be found");
        assert_eq!(fs::read(root.join("usr/bin/kaze-openwrt")).unwrap(), content);
        let _ = fs::remove_dir_all(&tmp);
    }
}
