use base64::{engine::general_purpose::STANDARD, Engine};
use kaze_core::models::SystemAppProcess;
use std::{
    collections::HashMap,
    path::Path,
    sync::{LazyLock, Mutex},
};

#[derive(Clone, Debug)]
struct RegisteredApp {
    #[cfg(target_os = "linux")]
    key: String,
    #[cfg(target_os = "linux")]
    name: String,
    exe_path: String,
}

// Cumulative registry populated from native process enumeration so exited apps
// in closed connections / traffic history retain their icon lookup metadata.
static APPS: LazyLock<Mutex<HashMap<String, RegisteredApp>>> = LazyLock::new(Default::default);
// Bounded in-memory cache of resolved data URLs (or negative hits) to avoid repeated disk scans.
static ICON_CACHE: LazyLock<Mutex<HashMap<String, Option<String>>>> = LazyLock::new(Default::default);
static WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);

const MAX_REGISTERED_APPS: usize = 256;
const MAX_ICON_CACHE_ENTRIES: usize = 96;
const MAX_PNG_BYTES: usize = 128 * 1024;
const MAX_SVG_BYTES: usize = 128 * 1024;

pub fn clear_icon_cache() {
    if let Ok(mut cache) = ICON_CACHE.lock() {
        cache.clear();
        cache.shrink_to_fit();
    }
}

fn norm_lookup_key(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    lower
        .strip_suffix(".exe")
        .unwrap_or(&lower)
        .trim()
        .to_string()
}

pub fn register(apps: &[SystemAppProcess]) {
    let Ok(mut current) = APPS.lock() else {
        return;
    };
    if current.len() > MAX_REGISTERED_APPS {
        current.clear();
    }
    for app in apps {
        if app.exe_path.is_empty() && app.key.is_empty() {
            continue;
        }
        let info = RegisteredApp {
            #[cfg(target_os = "linux")]
            key: app.key.clone(),
            #[cfg(target_os = "linux")]
            name: app.name.clone(),
            exe_path: app.exe_path.clone(),
        };
        if !app.key.is_empty() {
            current.insert(app.key.clone(), info.clone());
            let nk = norm_lookup_key(&app.key);
            if !nk.is_empty() {
                current.insert(nk, info.clone());
            }
        }
        for alias in [&app.rule_process_name, &app.name] {
            let na = norm_lookup_key(alias);
            if !na.is_empty() {
                current.entry(na).or_insert_with(|| info.clone());
            }
        }
        for child in &app.child_names {
            let nc = norm_lookup_key(child);
            if !nc.is_empty() {
                current.entry(nc).or_insert_with(|| info.clone());
            }
        }
    }
}

fn encode_icon_data_url(bytes: &[u8]) -> Option<String> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") && bytes.len() <= MAX_PNG_BYTES {
        return Some(format!("data:image/png;base64,{}", STANDARD.encode(bytes)));
    }
    if bytes.len() <= MAX_SVG_BYTES {
        if let Ok(text) = std::str::from_utf8(bytes) {
            let trimmed = text.trim_start_matches('\u{feff}').trim_start();
            let lower = trimmed.to_ascii_lowercase();
            if (lower.starts_with("<svg") || lower.starts_with("<?xml"))
                && lower.contains("<svg")
                && !lower.contains("<script")
            {
                return Some(format!(
                    "data:image/svg+xml;base64,{}",
                    STANDARD.encode(bytes)
                ));
            }
        }
    }
    None
}

#[tauri::command]
pub async fn get_app_icon(key: String) -> Option<String> {
    let trimmed = key.trim();
    if trimmed.is_empty() || trimmed.len() > 160 {
        return None;
    }

    let registered = {
        let map = APPS.lock().ok()?;
        map.get(trimmed)
            .or_else(|| map.get(&norm_lookup_key(trimmed)))
            .cloned()
    };

    let cache_key = match &registered {
        Some(app) if !app.exe_path.is_empty() => format!("exe:{}", app.exe_path),
        _ => format!("name:{}", norm_lookup_key(trimmed)),
    };

    if let Ok(cache) = ICON_CACHE.lock() {
        if let Some(cached) = cache.get(&cache_key) {
            return cached.clone();
        }
    }

    let key_owned = trimmed.to_string();
    let permit = WORKERS.acquire().await.ok()?;
    let resolved = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let raw = extract_for_app(registered.as_ref(), &key_owned)?;
        encode_icon_data_url(&raw)
    })
    .await
    .ok()
    .flatten();

    if let Ok(mut cache) = ICON_CACHE.lock() {
        if cache.len() >= MAX_ICON_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(cache_key, resolved.clone());
    }
    resolved
}

#[cfg(windows)]
fn extract_for_app(app: Option<&RegisteredApp>, _key: &str) -> Option<Vec<u8>> {
    let path = app.map(|a| a.exe_path.as_str()).filter(|s| !s.is_empty())?;
    extract(Path::new(path))
}

#[cfg(windows)]
fn extract(path: &Path) -> Option<Vec<u8>> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::{
        Graphics::Gdi::*,
        System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
        UI::{Shell::*, WindowsAndMessaging::*},
    };
    if !path.is_absolute() || path.to_string_lossy().starts_with(r"\\") {
        return None;
    }
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();

    // Render into a top-down 32-bit DIB. Copy pixels before releasing all GDI/COM handles.
    let mut pixels = unsafe {
        let com_hr = CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED as u32);
        let need_uninit = com_hr >= 0;

        let mut file = SHFILEINFOW::default();
        let ok = SHGetFileInfoW(
            wide.as_ptr(),
            0,
            &mut file,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        ) != 0;

        let mut rgba = None;
        if ok && !file.hIcon.is_null() {
            let dc = CreateCompatibleDC(null_mut());
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = 32;
            info.bmiHeader.biHeight = -32;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let mut bits = null_mut();
            let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if !dc.is_null() && !bmp.is_null() && !bits.is_null() {
                let old = SelectObject(dc, bmp);
                std::ptr::write_bytes(bits.cast::<u8>(), 0, 4096);
                if DrawIconEx(dc, 0, 0, file.hIcon, 32, 32, 0, null_mut(), DI_NORMAL) != 0 {
                    GdiFlush();
                    let mut buf = std::slice::from_raw_parts(bits.cast::<u8>(), 4096).to_vec();
                    // Legacy 24-bit masked icons draw RGB with alpha=0 into a 32-bit DIB:
                    // fall back to the icon's mask bitmap so opaque pixels aren't discarded.
                    if buf.chunks_exact(4).all(|v| v[3] == 0)
                        && buf.chunks_exact(4).any(|v| v[0] != 0 || v[1] != 0 || v[2] != 0)
                    {
                        std::ptr::write_bytes(bits.cast::<u8>(), 0xFF, 4096);
                        if DrawIconEx(dc, 0, 0, file.hIcon, 32, 32, 0, null_mut(), DI_MASK) != 0 {
                            GdiFlush();
                            let mask = std::slice::from_raw_parts(bits.cast::<u8>(), 4096);
                            for (px, m) in buf.chunks_exact_mut(4).zip(mask.chunks_exact(4)) {
                                // In an icon AND mask, 0 = opaque pixel, 255 = transparent.
                                if m[0] == 0 {
                                    px[3] = 255;
                                }
                            }
                        } else {
                            for px in buf.chunks_exact_mut(4) {
                                if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                                    px[3] = 255;
                                }
                            }
                        }
                    }
                    rgba = Some(buf);
                }
                SelectObject(dc, old);
            }
            if !bmp.is_null() {
                DeleteObject(bmp);
            }
            if !dc.is_null() {
                DeleteDC(dc);
            }
            DestroyIcon(file.hIcon);
        }

        if need_uninit {
            CoUninitialize();
        }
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
fn extract_for_app(app: Option<&RegisteredApp>, _key: &str) -> Option<Vec<u8>> {
    let path = app.map(|a| a.exe_path.as_str()).filter(|s| !s.is_empty())?;
    extract(Path::new(path))
}

#[cfg(target_os = "macos")]
fn extract(path: &Path) -> Option<Vec<u8>> {
    use std::{fs, process::Command};
    let bundle = path
        .ancestors()
        .filter(|p| p.extension().is_some_and(|x| x == "app"))
        .last()?;
    let contents = bundle.join("Contents");
    let plist = contents.join("Info.plist");

    let mut icon_name: Option<String> = None;
    for plist_key in ["CFBundleIconFile", "CFBundleIconName"] {
        let Ok(result) = Command::new("/usr/bin/plutil")
            .args(["-extract", plist_key, "raw", "-o", "-"])
            .arg(&plist)
            .output()
        else {
            continue;
        };
        if result.status.success() {
            if let Ok(s) = std::str::from_utf8(&result.stdout) {
                let t = s.trim();
                if !t.is_empty() && !t.contains('/') {
                    icon_name = Some(t.to_string());
                    break;
                }
            }
        }
    }
    let file = icon_name?;
    let resources = contents.join("Resources");
    let mut icon = resources.join(&file);
    if !icon.exists() && !file.to_ascii_lowercase().ends_with(".icns") {
        // Append `.icns` without clobbering dots in names like `com.foo.app`.
        icon = resources.join(format!("{}.icns", file));
    }
    if !icon.exists() {
        return None;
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
#[derive(Clone, Debug)]
struct DesktopEntryInfo {
    stem: String,
    name: String,
    exec_path: String,
    exec_base: String,
    try_exec_path: String,
    try_exec_base: String,
    wm_class: String,
    icon: String,
}

#[cfg(target_os = "linux")]
static DESKTOP_INDEX: LazyLock<Vec<DesktopEntryInfo>> = LazyLock::new(build_linux_desktop_index);

#[cfg(target_os = "linux")]
fn linux_data_roots() -> Vec<std::path::PathBuf> {
    use std::{env, path::PathBuf};
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut push_unique = |p: PathBuf| {
        if !p.as_os_str().is_empty() && !roots.contains(&p) {
            roots.push(p);
        }
    };
    if let Some(d) = dirs::data_dir() {
        push_unique(d.clone());
        push_unique(d.join("flatpak/exports/share"));
    }
    for p in env::split_paths(
        &env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into()),
    ) {
        push_unique(p);
    }
    for extra in [
        "/usr/local/share",
        "/usr/share",
        "/var/lib/flatpak/exports/share",
        "/var/lib/snapd/desktop",
    ] {
        push_unique(PathBuf::from(extra));
    }
    roots
}

/// Parses a freedesktop `.desktop` `Exec=` line, skipping `env`, `KEY=VAL` assignments,
/// quotes, and wrapper commands (`flatpak run`, `snap run`, `nohup`) to locate the real executable.
#[cfg(target_os = "linux")]
fn parse_desktop_exec(raw: &str) -> String {
    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_quote: Option<char> = None;
    let mut escaped = false;

    for ch in raw.trim().chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quote != Some('\'') {
            escaped = true;
            continue;
        }
        if let Some(q) = in_quote {
            if ch == q {
                in_quote = None;
            } else {
                cur.push(ch);
            }
            continue;
        }
        match ch {
            '"' | '\'' => in_quote = Some(ch),
            c if c.is_whitespace() => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }

    let mut i = 0;
    while i < tokens.len() {
        let tok = tokens[i].as_str();
        let base = Path::new(tok)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(tok);
        if matches!(base, "env" | "nohup" | "nice" | "ionice" | "dbus-launch") {
            i += 1;
            continue;
        }
        // Skip env flags like `-u VAR` or `KEY=VALUE` assignments
        if tok.starts_with('-') && i > 0 {
            i += 1;
            continue;
        }
        if tok.contains('=') && !tok.starts_with('/') && !tok.starts_with('.') {
            i += 1;
            continue;
        }
        // Handle `flatpak run [--flags] <app.id>` or `snap run <app>`
        if matches!(base, "flatpak" | "snap") && tokens.get(i + 1).map(String::as_str) == Some("run")
        {
            i += 2;
            while i < tokens.len() && tokens[i].starts_with('-') {
                i += 1;
            }
            return tokens.get(i).cloned().unwrap_or_default();
        }
        return tok.to_string();
    }
    String::new()
}

#[cfg(target_os = "linux")]
fn strip_launcher_suffix(raw: &str) -> String {
    let mut s = raw.trim().to_ascii_lowercase();
    for suffix in [
        "-stable",
        "-browser",
        "-desktop",
        "-canary",
        "-nightly",
        "-beta",
        "-dev",
        "-bin",
        ".bin",
        ".real",
        ".sh",
    ] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            if !stripped.is_empty() {
                s = stripped.to_string();
            }
        }
    }
    s
}

#[cfg(target_os = "linux")]
fn normalize_app_slug(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

#[cfg(target_os = "linux")]
fn build_linux_desktop_index() -> Vec<DesktopEntryInfo> {
    use std::fs;
    let mut out = Vec::new();
    for root in linux_data_roots() {
        let Ok(entries) = fs::read_dir(root.join("applications")) else {
            continue;
        };
        for file in entries.flatten().take(1536) {
            let p = file.path();
            if p.extension().is_none_or(|s| s != "desktop")
                || !file
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.len() < 65536)
            {
                continue;
            }
            let Ok(text) = fs::read_to_string(&p) else {
                continue;
            };
            let Some(entry) = text
                .split("[Desktop Entry]")
                .nth(1)
                .and_then(|s| s.split("\n[").next())
            else {
                continue;
            };
            let field = |k: &str| {
                entry
                    .lines()
                    .find_map(|l| l.trim_end().strip_prefix(k))
                    .map(|v| v.trim().to_string())
                    .unwrap_or_default()
            };
            let icon = field("Icon=");
            if icon.is_empty() {
                continue;
            }
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let exec_path = parse_desktop_exec(&field("Exec="));
            let exec_base = Path::new(&exec_path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let try_exec_path = field("TryExec=");
            let try_exec_base = Path::new(&try_exec_path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            out.push(DesktopEntryInfo {
                stem,
                name: field("Name="),
                exec_path,
                exec_base,
                try_exec_path,
                try_exec_base,
                wm_class: field("StartupWMClass="),
                icon,
            });
        }
    }
    out
}

#[cfg(target_os = "linux")]
fn read_linux_icon_file(path: &Path) -> Option<Vec<u8>> {
    use std::fs;
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let max_len = match ext.as_str() {
        "png" => MAX_PNG_BYTES as u64,
        "svg" => MAX_SVG_BYTES as u64,
        _ => return None,
    };
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > max_len {
        return None;
    }
    fs::read(path).ok()
}

#[cfg(target_os = "linux")]
fn resolve_linux_icon_name(icon: &str) -> Option<Vec<u8>> {
    use std::{fs, path::PathBuf};
    let icon = icon.trim();
    if icon.is_empty() {
        return None;
    }
    let icon_path = Path::new(icon);
    if icon_path.is_absolute() {
        if let Some(bytes) = read_linux_icon_file(icon_path) {
            return Some(bytes);
        }
        if icon_path.extension().is_none() {
            for ext in ["png", "svg"] {
                let candidate = PathBuf::from(format!("{}.{}", icon, ext));
                if let Some(bytes) = read_linux_icon_file(&candidate) {
                    return Some(bytes);
                }
            }
        }
        return None;
    }
    if icon.contains('/') || icon.contains("..") {
        return None;
    }

    let base_name = icon
        .strip_suffix(".png")
        .or_else(|| icon.strip_suffix(".svg"))
        .unwrap_or(icon);
    let png_name = format!("{}.png", base_name);
    let svg_name = format!("{}.svg", base_name);

    let roots = linux_data_roots();
    // Preferred raster sizes first for crisp downscaling, then high-res & scalable SVG
    const SIZES: &[&str] = &[
        "48x48",
        "64x64",
        "32x32",
        "128x128",
        "256x256",
        "256x256@2",
        "512x512",
        "24x24",
        "16x16",
        "scalable",
    ];
    const CATEGORIES: &[&str] = &["apps", "apps-extra", "status", "categories"];

    for root in &roots {
        let icons_dir = root.join("icons");
        let mut themes: Vec<PathBuf> = Vec::new();
        for pref in ["hicolor", "Adwaita", "Papirus", "Yaru", "breeze"] {
            let td = icons_dir.join(pref);
            if td.is_dir() {
                themes.push(td);
            }
        }
        if let Ok(entries) = fs::read_dir(&icons_dir) {
            for e in entries.flatten().take(32) {
                let p = e.path();
                if p.is_dir() && !themes.contains(&p) {
                    themes.push(p);
                }
            }
        }
        for theme in &themes {
            for size in SIZES {
                let is_scalable = *size == "scalable";
                for cat in CATEGORIES {
                    let dir = theme.join(size).join(cat);
                    if !dir.is_dir() {
                        continue;
                    }
                    if is_scalable {
                        if let Some(bytes) = read_linux_icon_file(&dir.join(&svg_name)) {
                            return Some(bytes);
                        }
                    } else {
                        if let Some(bytes) = read_linux_icon_file(&dir.join(&png_name)) {
                            return Some(bytes);
                        }
                        if let Some(bytes) = read_linux_icon_file(&dir.join(&svg_name)) {
                            return Some(bytes);
                        }
                    }
                }
            }
        }
        for file_name in [&png_name, &svg_name] {
            if let Some(bytes) = read_linux_icon_file(&root.join("pixmaps").join(file_name)) {
                return Some(bytes);
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn match_linux_desktop_icon(
    exe_path: Option<&Path>,
    app_key: &str,
    display_name: &str,
) -> Option<String> {
    let exe_str = exe_path.and_then(|p| p.to_str()).unwrap_or("");
    let exe_base = exe_path
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let exe_base_low = exe_base.to_ascii_lowercase();
    let exe_base_stripped = strip_launcher_suffix(&exe_base_low);

    // Collect normalized candidate tokens from key, exe basename, parent dir, and English parts of display name
    let mut exact_tokens: Vec<String> = Vec::new();
    let mut slug_tokens: Vec<String> = Vec::new();
    let mut push_tok = |s: &str| {
        let low = s.trim().to_ascii_lowercase();
        if low.len() >= 2 && !exact_tokens.contains(&low) {
            exact_tokens.push(low.clone());
        }
        let stripped = strip_launcher_suffix(&low);
        if stripped.len() >= 2 && !exact_tokens.contains(&stripped) {
            exact_tokens.push(stripped);
        }
        let slug = normalize_app_slug(s);
        if slug.len() >= 3 && !slug_tokens.contains(&slug) {
            slug_tokens.push(slug);
        }
    };
    push_tok(exe_base);
    push_tok(app_key);
    push_tok(display_name);
    // Extract parenthetical English name such as "飞书 (Feishu)" -> "Feishu", "微信 (WeChat)" -> "WeChat"
    if let Some(start) = display_name.find('(') {
        if let Some(end) = display_name[start + 1..].find(')') {
            push_tok(&display_name[start + 1..start + 1 + end]);
        }
    }
    // Extract parent directory token for `/opt/google/chrome/chrome`, `/opt/bytedance/feishu/feishu`, `/opt/docker-desktop/...`
    if let Some(parent_name) = exe_path
        .and_then(|p| p.parent())
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
    {
        if !matches!(parent_name, "bin" | "sbin" | "usr" | "lib" | "libexec" | "opt") {
            push_tok(parent_name);
        }
    }

    let mut best_score: u32 = 0;
    let mut best_icon: Option<&str> = None;

    for entry in DESKTOP_INDEX.iter() {
        let mut score: u32 = 0;

        if !exe_str.is_empty()
            && (entry.exec_path == exe_str || entry.try_exec_path == exe_str)
        {
            score = score.max(100);
        }

        let e_base_low = entry.exec_base.to_ascii_lowercase();
        let te_base_low = entry.try_exec_base.to_ascii_lowercase();
        let e_base_stripped = strip_launcher_suffix(&e_base_low);
        let te_base_stripped = strip_launcher_suffix(&te_base_low);
        let wm_low = entry.wm_class.to_ascii_lowercase();
        let stem_low = entry.stem.to_ascii_lowercase();
        let name_low = entry.name.to_ascii_lowercase();

        if !exe_base_low.is_empty()
            && (e_base_low == exe_base_low || te_base_low == exe_base_low)
        {
            score = score.max(92);
        }
        if !exe_base_stripped.is_empty()
            && (e_base_stripped == exe_base_stripped || te_base_stripped == exe_base_stripped)
        {
            score = score.max(85);
        }

        for tok in &exact_tokens {
            if !wm_low.is_empty() && wm_low == *tok {
                score = score.max(84);
            }
            if !e_base_low.is_empty() && (e_base_low == *tok || e_base_stripped == *tok) {
                score = score.max(82);
            }
            if !stem_low.is_empty() && (stem_low == *tok || strip_launcher_suffix(&stem_low) == *tok)
            {
                score = score.max(78);
            }
            if !name_low.is_empty() && name_low == *tok {
                score = score.max(76);
            }
        }

        // Vendor-prefixed launcher match (e.g. `google-chrome-stable` ends with `-chrome`,
        // `bytedance-feishu-stable` ends with `-feishu`, `docker-desktop` matches `Docker Desktop` slug)
        let entry_slugs = [
            normalize_app_slug(&entry.name),
            normalize_app_slug(&entry.stem),
            normalize_app_slug(&entry.wm_class),
            normalize_app_slug(&e_base_stripped),
        ];
        for slug in &slug_tokens {
            if entry_slugs.iter().any(|es| !es.is_empty() && es == slug) {
                score = score.max(74);
            }
        }
        for tok in &exact_tokens {
            if tok.len() >= 4 {
                let suffix_pat = format!("-{}", tok);
                if e_base_stripped.ends_with(&suffix_pat)
                    || stem_low.ends_with(&suffix_pat)
                    || wm_low.ends_with(&suffix_pat)
                {
                    score = score.max(70);
                }
            }
        }

        // Prefer non-handler desktop entries over `*-handler.desktop` when scores tie
        if score > 0 && stem_low.contains("handler") {
            score = score.saturating_sub(5);
        }

        if score > best_score {
            best_score = score;
            best_icon = Some(entry.icon.as_str());
        }
    }

    best_icon.map(|s| s.to_string())
}

#[cfg(target_os = "linux")]
fn extract_for_app(app: Option<&RegisteredApp>, key: &str) -> Option<Vec<u8>> {
    let exe_path = app
        .map(|a| a.exe_path.as_str())
        .filter(|s| !s.is_empty())
        .map(Path::new);
    let lookup_key = app.map(|a| a.key.as_str()).unwrap_or(key);
    let display_name = app.map(|a| a.name.as_str()).unwrap_or(key);

    if let Some(icon_name) = match_linux_desktop_icon(exe_path, lookup_key, display_name) {
        if let Some(bytes) = resolve_linux_icon_name(&icon_name) {
            return Some(bytes);
        }
    }

    // Fallback: try icon theme lookup directly by basename / key
    let mut fallbacks: Vec<String> = Vec::new();
    if let Some(base) = exe_path.and_then(|p| p.file_name()).and_then(|s| s.to_str()) {
        fallbacks.push(base.to_string());
        fallbacks.push(base.to_ascii_lowercase());
    }
    let clean_key = norm_lookup_key(lookup_key);
    if !clean_key.is_empty() && !clean_key.contains('/') && !clean_key.contains("..") {
        fallbacks.push(clean_key);
    }
    for cand in fallbacks {
        if let Some(bytes) = resolve_linux_icon_name(&cand) {
            return Some(bytes);
        }
    }
    None
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn extract_for_app(_app: Option<&RegisteredApp>, _key: &str) -> Option<Vec<u8>> {
    None
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::*;

    #[test]
    fn parses_env_wrapped_and_quoted_desktop_exec() {
        assert_eq!(
            parse_desktop_exec(
                r#"env "FREETYPE_PROPERTIES=cff:no-stem-darkening=0" ELECTRON_OZONE_PLATFORM_HINT=auto /home/user/software/Antigravity-x64/antigravity --ozone-platform-hint=auto %U"#
            ),
            "/home/user/software/Antigravity-x64/antigravity"
        );
        assert_eq!(
            parse_desktop_exec(r#""/usr/bin/google-chrome-stable" %U"#),
            "/usr/bin/google-chrome-stable"
        );
        assert_eq!(
            parse_desktop_exec("flatpak run --branch=stable org.mozilla.firefox %u"),
            "org.mozilla.firefox"
        );
    }

    #[tokio::test]
    async fn resolves_real_linux_desktop_app_icons_and_rejects_traversal() {
        assert!(get_app_icon("../../etc/passwd".into()).await.is_none());
        let apps = kaze_core::sysproc::list_system_processes();
        register(&apps);
        let mut resolved = Vec::new();
        for app in apps.iter().take(25) {
            if let Some(data_url) = get_app_icon(app.key.clone()).await {
                assert!(
                    data_url.starts_with("data:image/png;base64,")
                        || data_url.starts_with("data:image/svg+xml;base64,"),
                    "unexpected data url for {}: {}",
                    app.key,
                    &data_url[..data_url.len().min(48)]
                );
                resolved.push(app.name.clone());
            }
        }
        eprintln!("Resolved {} Linux desktop icons: {:?}", resolved.len(), resolved);
    }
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
