use base64::{engine::general_purpose::STANDARD, Engine};
use kaze_core::models::SystemAppProcess;
use std::{
    collections::HashMap,
    path::Path,
    sync::{LazyLock, Mutex},
};

// Only allow executable paths from the last native process enumeration.
static APPS: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);
static WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
pub fn register(apps: &[SystemAppProcess]) {
    let paths = apps
        .iter()
        .filter(|a| !a.exe_path.is_empty())
        .map(|a| (a.key.clone(), a.exe_path.clone()))
        .collect();
    if let Ok(mut current) = APPS.lock() {
        *current = paths;
    }
}

#[tauri::command]
pub async fn get_app_icon(key: String) -> Option<String> {
    let path = APPS.lock().ok()?.get(&key)?.clone();
    let permit = WORKERS.acquire().await.ok()?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let icon = extract(Path::new(&path))?;
        if icon.len() > 128 * 1024 || !icon.starts_with(b"\x89PNG\r\n\x1a\n") {
            return None;
        }
        Some(format!("data:image/png;base64,{}", STANDARD.encode(icon)))
    })
    .await
    .ok()
    .flatten()
}

#[cfg(windows)]
fn extract(path: &Path) -> Option<Vec<u8>> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::{
        Graphics::Gdi::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    };
    if !path.is_absolute() || path.to_string_lossy().starts_with(r"\\") {
        return None;
    }
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // Render into a top-down 32-bit DIB. Copy pixels before releasing all GDI handles.
    let mut pixels = unsafe {
        let mut file = SHFILEINFOW::default();
        if SHGetFileInfoW(
            wide.as_ptr(),
            0,
            &mut file,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        ) == 0
        {
            return None;
        }
        let dc = CreateCompatibleDC(null_mut());
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = 32;
        info.bmiHeader.biHeight = -32;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let mut rgba = None;
        if !dc.is_null() && !bmp.is_null() && !bits.is_null() {
            let old = SelectObject(dc, bmp);
            std::ptr::write_bytes(bits.cast::<u8>(), 0, 4096);
            if DrawIconEx(dc, 0, 0, file.hIcon, 32, 32, 0, null_mut(), DI_NORMAL) != 0 {
                GdiFlush();
                rgba = Some(std::slice::from_raw_parts(bits.cast::<u8>(), 4096).to_vec());
            }
            SelectObject(dc, old);
        }
        DeleteObject(bmp);
        DeleteDC(dc);
        DestroyIcon(file.hIcon);
        rgba?
    };
    if pixels.chunks_exact(4).all(|v| v[3] == 0) {
        return None;
    }
    for px in pixels.chunks_exact_mut(4) {
        px.swap(0, 2);
        let alpha = px[3] as u32;
        if alpha > 0 && alpha < 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255) / alpha).min(255) as u8;
            }
        }
    }
    let mut out = Vec::new();
    let mut png = png::Encoder::new(&mut out, 32, 32);
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    png.write_header().ok()?.write_image_data(&pixels).ok()?;
    Some(out)
}

#[cfg(target_os = "macos")]
fn extract(path: &Path) -> Option<Vec<u8>> {
    use std::{fs, process::Command};
    let bundle = path
        .ancestors()
        .filter(|p| p.extension().is_some_and(|x| x == "app"))
        .last()?;
    let contents = bundle.join("Contents");
    let result = Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleIconFile", "raw", "-o", "-"])
        .arg(contents.join("Info.plist"))
        .output()
        .ok()?;
    if !result.status.success() {
        return None;
    }
    let file = std::str::from_utf8(&result.stdout).ok()?.trim();
    if file.is_empty() || file.contains('/') {
        return None;
    }
    let mut icon = contents.join("Resources").join(file);
    if !icon.exists() {
        icon.set_extension("icns");
    }
    let tmp = std::env::temp_dir().join(format!("mio-{}.png", uuid::Uuid::new_v4()));
    let result = Command::new("/usr/bin/sips")
        .args(["-s", "format", "png", "-Z", "32"])
        .arg(icon)
        .arg("--out")
        .arg(&tmp)
        .output()
        .ok()?;
    let bytes = if result.status.success() {
        fs::read(&tmp).ok()
    } else {
        None
    };
    let _ = fs::remove_file(tmp);
    bytes
}

#[cfg(target_os = "linux")]
fn extract(path: &Path) -> Option<Vec<u8>> {
    use std::{env, fs};
    let name = path.file_name()?.to_str()?;
    let mut roots: Vec<_> = dirs::data_dir().into_iter().collect();
    roots.extend(env::split_paths(
        &env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into()),
    ));
    let read = |p: &Path| {
        if p.extension()? != "png" || fs::metadata(p).ok()?.len() > 131072 {
            return None;
        }
        fs::read(p).ok()
    };
    let mut icon = name.to_string();
    'outer: for root in &roots {
        let Ok(entries) = fs::read_dir(root.join("applications")) else {
            continue;
        };
        for file in entries.flatten().take(1024) {
            if file.path().extension().is_none_or(|s| s != "desktop")
                || !file
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.len() < 65536)
            {
                continue;
            }
            let Ok(text) = fs::read_to_string(file.path()) else {
                continue;
            };
            let Some(entry) = text
                .split("[Desktop Entry]")
                .nth(1)
                .and_then(|s| s.split("\n[").next())
            else {
                continue;
            };
            let field = |k: &str| entry.lines().find_map(|l| l.strip_prefix(k));
            let exe = field("Exec=")
                .unwrap_or("")
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches('"');
            if Path::new(exe).file_name() == path.file_name() {
                if let Some(value) = field("Icon=") {
                    icon = value.to_string();
                    break 'outer;
                }
            }
        }
    }
    if Path::new(&icon).is_absolute() {
        return read(Path::new(&icon));
    }
    if icon.contains('/') {
        return None;
    }
    let file = format!("{}.png", icon.trim_end_matches(".png"));
    for root in roots {
        let dir = root.join("icons");
        let mut themes = vec![dir.join("hicolor"), dir.join("Adwaita")];
        if let Ok(entries) = fs::read_dir(&dir) {
            themes.extend(entries.flatten().take(32).map(|e| e.path()));
        }
        for theme in themes {
            for size in ["32x32", "48x48", "64x64", "24x24", "128x128", "16x16"] {
                if let Some(bytes) = read(&theme.join(size).join("apps").join(&file)) {
                    return Some(bytes);
                }
            }
        }
        if let Some(bytes) = read(&root.join("pixmaps").join(&file)) {
            return Some(bytes);
        }
    }
    None
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn extract(_: &Path) -> Option<Vec<u8>> {
    None
}

#[cfg(all(test, windows))]
#[tokio::test]
async fn process_list_keys_resolve_to_png_and_unknown_paths_are_rejected() {
    let apps = kaze_core::sysproc::list_system_processes();
    register(&apps);
    assert!(get_app_icon("unregistered.exe".into()).await.is_none());
    let mut count = 0;
    for app in apps.iter().filter(|app| !app.exe_path.is_empty()).take(20) {
        if let Some(value) = get_app_icon(app.key.clone()).await {
            assert!(value.starts_with("data:image/png;base64,iVBOR"));
            count += 1;
        }
    }
    eprintln!("Resolved {count} icons in a sample of up to 20 running applications");
}

#[cfg(all(test, windows))]
#[test]
fn extracts_local_executable_icon() {
    let exe = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap()).join("explorer.exe");
    assert!(extract(&exe).unwrap().starts_with(b"\x89PNG"));
}
