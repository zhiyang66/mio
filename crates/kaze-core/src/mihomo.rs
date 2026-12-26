use crate::config_gen;
use crate::models::{
    AppConfig, ConnectionItem, ConnectionsSnapshot, CoreStatus, FilteredNodeItem, LogEntry,
    PortConflictInfo, ProxiesOverview, ProxyGroupItem, ProxyNodeItem, SubscriptionTrafficInfo,
    TrafficSnapshot, TunPermissionInfo,
};
use crate::traffic_stats::{TrafficStatsSnapshot, TrafficStatsStore};
use crate::{store, sub_fetch};
use anyhow::{anyhow, Context, Result};
use chrono::{Local, Utc};
use reqwest::Client;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

const MAX_LOGS: usize = 300;
const MAX_CLOSED_CONNECTIONS: usize = 150;

#[derive(Default)]
struct ConnectionTracker {
    prev_active: HashMap<String, ConnectionItem>,
    closed: VecDeque<ConnectionItem>,
}

impl ConnectionTracker {
    fn ingest(&mut self, active: &[ConnectionItem], now_ms: i64) {
        let mut next_active = HashMap::with_capacity(active.len());
        for item in active {
            next_active.insert(item.id.clone(), item.clone());
        }
        let mut newly_closed: Vec<ConnectionItem> = Vec::new();
        for (id, mut old) in self.prev_active.drain() {
            if !next_active.contains_key(&id) {
                old.closed_at = Some(now_ms);
                newly_closed.push(old);
            }
        }
        // Preserve newest-started closed items at the front of the ring buffer
        newly_closed.sort_by(|a, b| b.start.cmp(&a.start));
        for item in newly_closed.into_iter().rev() {
            if let Some(pos) = self.closed.iter().position(|c| c.id == item.id) {
                self.closed.remove(pos);
            }
            self.closed.push_front(item);
            while self.closed.len() > MAX_CLOSED_CONNECTIONS {
                self.closed.pop_back();
            }
        }
        self.prev_active = next_active;
    }

    fn snapshot_closed(&self) -> Vec<ConnectionItem> {
        self.closed.iter().cloned().collect()
    }

    fn flush_active_as_closed(&mut self, now_ms: i64) {
        self.ingest(&[], now_ms);
    }
}

// Use the same Mihomo series for the badge and the on-demand detail chart.
fn delay_series<'a>(node: &'a Value, test_url: &str) -> &'a Value {
    if let Some(extra) = node.get("extra").and_then(Value::as_object) {
        if let Some(series) = extra.get(test_url).or_else(|| extra.values().next()) {
            if series["history"].as_array().is_some_and(|v| !v.is_empty()) {
                return series;
            }
        }
    }
    node
}

fn delay_history(node: &Value, test_url: &str) -> Vec<Value> {
    let Some(history) = delay_series(node, test_url)["history"].as_array() else {
        return Vec::new();
    };
    history[history.len().saturating_sub(20)..].iter().filter_map(|sample| {
        let ms = sample.get("delay")?.as_u64()?;
        let at = sample.get("time").and_then(Value::as_str)
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|t| t.timestamp());
        Some(serde_json::json!({"at": at, "ms": ms}))
    }).collect()
}

fn parse_connections_payload(val: &Value) -> (u64, u64, u64, Vec<ConnectionItem>) {
    let download_total = val
        .get("downloadTotal")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let upload_total = val
        .get("uploadTotal")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let raw_memory = val.get("memory").and_then(|v| v.as_u64()).unwrap_or(0);

    let mut connections = Vec::new();
    if let Some(arr) = val.get("connections").and_then(|v| v.as_array()) {
        for item in arr {
            let id = item
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let meta = item.get("metadata");
            let host = meta
                .and_then(|m| m.get("host"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    meta.and_then(|m| m.get("sniffHost"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                })
                .or_else(|| {
                    meta.and_then(|m| m.get("destinationIP"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or("-")
                .to_string();
            let dst_port = meta
                .and_then(|m| m.get("destinationPort"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let source_ip = meta
                .and_then(|m| m.get("sourceIP"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let network = meta
                .and_then(|m| m.get("network"))
                .and_then(|v| v.as_str())
                .unwrap_or("tcp")
                .to_uppercase();
            let conn_type = meta
                .and_then(|m| m.get("type"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let process_path = meta
                .and_then(|m| m.get("processPath"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let raw_process = meta
                .and_then(|m| m.get("process"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let process = if !raw_process.is_empty() {
                raw_process.to_string()
            } else {
                process_path
                    .rsplit(['\\', '/'])
                    .next()
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("")
                    .to_string()
            };
            let rule = item
                .get("rule")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let rule_payload = item
                .get("rulePayload")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let chains = item
                .get("chains")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .rev()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let upload = item.get("upload").and_then(|v| v.as_u64()).unwrap_or(0);
            let download = item.get("download").and_then(|v| v.as_u64()).unwrap_or(0);
            let start = item
                .get("start")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            connections.push(ConnectionItem {
                id,
                host,
                dst_port,
                source_ip,
                network,
                conn_type,
                process,
                process_path,
                rule,
                rule_payload,
                chains,
                upload,
                download,
                start,
                closed_at: None,
            });
        }
    }

    // Most recent connections first
    connections.sort_by(|a, b| b.start.cmp(&a.start));
    (download_total, upload_total, raw_memory, connections)
}

pub struct MihomoManager {
    child: Arc<Mutex<Option<Child>>>,
    lifecycle_lock: Arc<Mutex<()>>,
    updater_failover_lock: Arc<Mutex<()>>,
    probe_lock: Arc<Mutex<()>>,
    logs: Arc<Mutex<VecDeque<LogEntry>>>,
    last_error: Arc<Mutex<Option<String>>>,
    version: Arc<Mutex<Option<String>>>,
    started_at: Arc<Mutex<Option<i64>>>,
    port_conflict: Arc<Mutex<Option<PortConflictInfo>>>,
    delays: Arc<Mutex<crate::delay_cache::DelayCache>>,
    node_providers: Arc<Mutex<HashMap<String, String>>>,
    active_ctrl: Arc<Mutex<Option<(String, String, bool)>>>,
    conn_tracker: Arc<Mutex<ConnectionTracker>>,
    traffic_stats: Arc<Mutex<TrafficStatsStore>>,
    tracker_task: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    http: Client,
}

impl Drop for MihomoManager {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.tracker_task.lock() {
            if let Some(handle) = guard.take() {
                handle.abort();
            }
        }
    }
}

impl MihomoManager {
    pub fn new() -> Self {
        let http = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(10))
            .build()
            .expect("failed to build local reqwest client");
        Self {
            child: Arc::new(Mutex::new(None)),
            lifecycle_lock: Arc::new(Mutex::new(())),
            updater_failover_lock: Arc::new(Mutex::new(())),
            probe_lock: Arc::new(Mutex::new(())),
            logs: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOGS))),
            last_error: Arc::new(Mutex::new(None)),
            version: Arc::new(Mutex::new(None)),
            started_at: Arc::new(Mutex::new(None)),
            port_conflict: Arc::new(Mutex::new(None)),
            delays: Arc::new(Mutex::new(crate::delay_cache::DelayCache::load())),
            node_providers: Arc::new(Mutex::new(HashMap::new())),
            active_ctrl: Arc::new(Mutex::new(None)),
            conn_tracker: Arc::new(Mutex::new(ConnectionTracker::default())),
            traffic_stats: Arc::new(Mutex::new(TrafficStatsStore::load_default())),
            tracker_task: std::sync::Mutex::new(None),
            http,
        }
    }

    pub fn target_sidecar_name() -> &'static str {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            "mihomo-x86_64-unknown-linux-gnu"
        }
        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        {
            "mihomo-aarch64-unknown-linux-gnu"
        }
        #[cfg(all(target_os = "linux", target_arch = "arm"))]
        {
            "mihomo-armv7-unknown-linux-musleabihf"
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            "mihomo-aarch64-apple-darwin"
        }
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        {
            "mihomo-x86_64-apple-darwin"
        }
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        {
            "mihomo-x86_64-pc-windows-msvc.exe"
        }
        #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
        {
            "mihomo-aarch64-pc-windows-msvc.exe"
        }
        #[cfg(not(any(
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "aarch64"),
            all(target_os = "linux", target_arch = "arm"),
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "x86_64"),
            all(target_os = "windows", target_arch = "x86_64"),
            all(target_os = "windows", target_arch = "aarch64")
        )))]
        {
            "mihomo"
        }
    }

    pub fn managed_binary_path() -> PathBuf {
        store::app_data_dir()
            .join("bin")
            .join(Self::target_sidecar_name())
    }

    pub fn find_binary() -> Option<PathBuf> {
        let plain_name = if cfg!(windows) { "mihomo.exe" } else { "mihomo" };
        let sidecar_name = Self::target_sidecar_name();

        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(env_bin) = std::env::var("KAZE_MIHOMO_BIN") {
            let trimmed = env_bin.trim();
            if !trimmed.is_empty() {
                candidates.push(PathBuf::from(trimmed));
            }
        }
        // Prefer user-upgraded core binary stored in writable app data directory
        candidates.push(Self::managed_binary_path());
        #[cfg(target_os = "linux")]
        {
            candidates.push(PathBuf::from("/tmp/kaze/bin/mihomo"));
            candidates.push(PathBuf::from("/usr/bin/mihomo"));
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join(plain_name));
                candidates.push(dir.join(sidecar_name));
                candidates.push(dir.join("binaries").join(sidecar_name));
            }
        }
        candidates.push(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../src-tauri/binaries")
                .join(sidecar_name),
        );

        for c in candidates {
            if c.is_file() {
                return Some(c);
            }
        }

        // Fallback to PATH lookup
        if let Ok(path_var) = std::env::var("PATH") {
            for dir in std::env::split_paths(&path_var) {
                let cand = dir.join(plain_name);
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
        None
    }

    pub async fn push_log(&self, level: &str, message: impl Into<String>) {
        let mut guard = self.logs.lock().await;
        if guard.len() >= MAX_LOGS {
            guard.pop_front();
        }
        guard.push_back(LogEntry {
            time: Local::now().format("%H:%M:%S").to_string(),
            level: level.to_string(),
            message: message.into(),
        });
    }

    pub async fn get_logs(&self) -> Vec<LogEntry> {
        self.logs.lock().await.iter().cloned().collect()
    }

    pub async fn lock_updater_failover(&self) -> tokio::sync::OwnedMutexGuard<()> {
        self.updater_failover_lock.clone().lock_owned().await
    }

    pub async fn clear_logs(&self) {
        self.logs.lock().await.clear();
    }

    fn base_url(cfg: &AppConfig) -> String {
        format!("http://127.0.0.1:{}", cfg.settings.controller_port)
    }

    fn auth_header(cfg: &AppConfig) -> String {
        format!("Bearer {}", cfg.settings.controller_secret)
    }

    pub async fn is_running(&self) -> (bool, Option<u32>) {
        let mut exited_unexpectedly = false;
        {
            let mut guard = self.child.lock().await;
            if let Some(ref mut ch) = *guard {
                match ch.try_wait() {
                    Ok(None) => return (true, ch.id()),
                    Ok(Some(_)) | Err(_) => {
                        *guard = None;
                        exited_unexpectedly = true;
                    }
                }
            }
        }
        if exited_unexpectedly {
            self.stop_connection_tracker().await;
            *self.active_ctrl.lock().await = None;
        }
        (false, None)
    }

    pub async fn cached_version(&self) -> Option<String> {
        self.version.lock().await.clone()
    }

    pub async fn status(&self, cfg: &AppConfig, tun_permission: TunPermissionInfo) -> CoreStatus {
        let (running, pid) = self.is_running().await;
        let bin = Self::find_binary();

        let version = if running {
            let cached = self.version.lock().await.clone();
            if cached.is_some() {
                cached
            } else if let Ok(v) = self.fetch_version(cfg).await {
                *self.version.lock().await = Some(v.clone());
                Some(v)
            } else {
                None
            }
        } else {
            self.version.lock().await.clone()
        };

        CoreStatus {
            running,
            version,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            binary_path: bin.map(|p| p.display().to_string()),
            config_path: store::mihomo_config_path().display().to_string(),
            data_dir: store::app_data_dir().display().to_string(),
            pid,
            started_at: if running {
                *self.started_at.lock().await
            } else {
                None
            },
            last_error: self.last_error.lock().await.clone(),
            port_conflict: if running {
                self.port_conflict.lock().await.clone()
            } else {
                None
            },
            tun_permission,
        }
    }

    pub async fn has_blocking_port_conflict(&self) -> bool {
        self.port_conflict
            .lock()
            .await
            .as_ref()
            .map(|c| c.actual_port == 0)
            .unwrap_or(false)
    }

    pub async fn start(&self, cfg: &AppConfig) -> Result<()> {
        let _guard = self.lifecycle_lock.lock().await;
        if self.is_running().await.0 { return Ok(()); }
        self.start_checked(cfg, true).await
    }

    async fn start_checked(&self, cfg: &AppConfig, entering: bool) -> Result<()> {
        use crate::diagnostics::network;
        // Skip direct connectivity rollback in `global` mode where a dead selected node is
        // expected to block arbitrary sites and does not indicate a TUN driver failure.
        let check_tun = entering
            && cfg.settings.enable_tun
            && !is_openwrt_runtime()
            && !cfg.settings.mode.eq_ignore_ascii_case("global");
        let before = network::baseline(check_tun).await;
        self.start_unlocked(cfg).await?;
        if network::lost_connectivity(before).await {
            self.stop_unlocked().await?;
            let reason = "启用 TUN 后两个原可达目标连续两轮均失败，已停止本次 TUN";
            self.push_log("warn", reason).await;
            return Err(anyhow!(reason));
        }
        Ok(())
    }

    async fn start_unlocked(&self, cfg: &AppConfig) -> Result<()> {
        let (running, _) = self.is_running().await;
        if running {
            return Ok(());
        }
        *self.port_conflict.lock().await = None;

        let bin = Self::find_binary()
            .ok_or_else(|| anyhow!("未找到 mihomo 内核二进制文件，请运行 scripts/download-mihomo.sh"))?;

        #[cfg(windows)]
        if cfg.settings.enable_tun {
            if let Ok(Some(message)) = tokio::task::spawn_blocking(crate::diagnostics::tun_preflight).await {
                self.push_log("warn", message).await;
            }
        }
        config_gen::write_mihomo_config(cfg)?;
        let runtime_dir = store::runtime_dir();
        let config_path = store::mihomo_config_path();

        // Reap any stale mihomo processes bound to the exact same runtime directory
        // (e.g. left behind after crashes, SIGKILL, or dev hot-reloads) before spawning.
        let cleaned = cleanup_stale_runtime_processes(runtime_dir.clone()).await;
        if cleaned > 0 {
            self.push_log(
                "warn",
                format!("已自动清理 {} 个残留的旧 Mihomo 内核进程", cleaned),
            )
            .await;
        }

        *self.last_error.lock().await = None;
        self.push_log(
            "info",
            format!("启动 Mihomo 内核: {}", bin.display()),
        )
        .await;

        let mut cmd = Command::new(&bin);
        cmd.arg("-d")
            .arg(&runtime_dir)
            .arg("-f")
            .arg(&config_path)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        // On OpenWrt routers (often 256MB-1GB RAM), inject conservative Go runtime memory limits
        // unless explicitly overridden by the user, preventing Mihomo heap growth from triggering OOM.
        if is_openwrt_runtime() {
            if let Some(mem_kb) = read_linux_mem_total_kb() {
                let (default_limit, default_gogc) = openwrt_go_mem_limits(mem_kb);
                let eff_limit = match std::env::var("GOMEMLIMIT").ok().filter(|v| !v.trim().is_empty()) {
                    Some(v) => v,
                    None => {
                        cmd.env("GOMEMLIMIT", &default_limit);
                        default_limit
                    }
                };
                let eff_gogc = match std::env::var("GOGC").ok().filter(|v| !v.trim().is_empty()) {
                    Some(v) => v,
                    None => {
                        cmd.env("GOGC", &default_gogc);
                        default_gogc
                    }
                };
                self.push_log(
                    "info",
                    format!(
                        "OpenWrt 内存保护已启用（总内存 {} MB → GOMEMLIMIT={}, GOGC={}）",
                        mem_kb / 1024,
                        eff_limit,
                        eff_gogc
                    ),
                )
                .await;
            }
        } else {
            // Keep desktop Mihomo Go heap lean without hurting throughput unless user overrides env vars.
            if std::env::var("GOMEMLIMIT").ok().filter(|v| !v.trim().is_empty()).is_none() {
                cmd.env("GOMEMLIMIT", "96MiB");
            }
            if std::env::var("GOGC").ok().filter(|v| !v.trim().is_empty()).is_none() {
                cmd.env("GOGC", "50");
            }
        }

        #[cfg(target_os = "windows")]
        {
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .with_context(|| format!("启动 mihomo 失败: {}", bin.display()))?;

        if let Some(pid) = child.id() {
            let _ = std::fs::write(runtime_dir.join("mihomo.pid"), pid.to_string());
        }

        if let Some(stdout) = child.stdout.take() {
            let logs = self.logs.clone();
            let last_err = self.last_error.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    let level = detect_log_level(&line);
                    if level == "error" {
                        *last_err.lock().await = Some(line.clone());
                    }
                    let mut guard = logs.lock().await;
                    if guard.len() >= MAX_LOGS {
                        guard.pop_front();
                    }
                    guard.push_back(LogEntry {
                        time: Local::now().format("%H:%M:%S").to_string(),
                        level,
                        message: line,
                    });
                }
            });
        }

        if let Some(stderr) = child.stderr.take() {
            let logs = self.logs.clone();
            let last_err = self.last_error.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    let level = detect_log_level(&line);
                    if level == "error" {
                        *last_err.lock().await = Some(line.clone());
                    }
                    let mut guard = logs.lock().await;
                    if guard.len() >= MAX_LOGS {
                        guard.pop_front();
                    }
                    guard.push_back(LogEntry {
                        time: Local::now().format("%H:%M:%S").to_string(),
                        level,
                        message: line,
                    });
                }
            });
        }

        *self.child.lock().await = Some(child);

        // Wait up to ~8s for external-controller to become ready (handles cold provider loads)
        for _ in 0..54 {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let (still_alive, _) = self.is_running().await;
            if !still_alive {
                let msg = self
                    .last_error
                    .lock()
                    .await
                    .clone()
                    .unwrap_or_else(|| "Mihomo 内核异常退出，请查看运行日志".to_string());
                *self.last_error.lock().await = Some(msg.clone());
                return Err(anyhow!(msg));
            }
            if let Ok(ver) = self.fetch_version(cfg).await {
                *self.version.lock().await = Some(ver.clone());
                *self.started_at.lock().await = Some(Local::now().timestamp());
                let base_url = Self::base_url(cfg);
                let auth_header = Self::auth_header(cfg);
                *self.active_ctrl.lock().await = Some((
                    base_url.clone(),
                    auth_header.clone(),
                    cfg.settings.enable_tun,
                ));
                self.start_connection_tracker(base_url, auth_header).await;
                self.verify_mixed_port_binding(cfg).await;
                self.spawn_provider_healthcheck_warmup(cfg);
                self.push_log("info", format!("Mihomo 就绪 ({})", ver))
                    .await;
                return Ok(());
            }
        }

        // Never leave a timed-out orphan child process behind
        let _ = self.stop_unlocked().await;
        let msg = "等待 Mihomo 控制接口就绪超时".to_string();
        *self.last_error.lock().await = Some(msg.clone());
        Err(anyhow!(msg))
    }

    fn abort_tracker_task(&self) {
        if let Ok(mut guard) = self.tracker_task.lock() {
            if let Some(prev) = guard.take() {
                prev.abort();
            }
        }
    }

    async fn start_connection_tracker(&self, base_url: String, auth_header: String) {
        self.abort_tracker_task();
        let is_openwrt = is_openwrt_runtime();
        let http = self.http.clone();
        let tracker = self.conn_tracker.clone();
        let delays = self.delays.clone();
        let stats = self.traffic_stats.clone();
        let weak_child = Arc::downgrade(&self.child);
        let url = format!("{}/connections", base_url);
        let handle = tokio::spawn(async move {
            let mut consecutive_errors: u32 = 0;
            loop {
                // Desktop: 500ms for smooth closed-connection history + stats;
                // OpenWrt: 10s ultra-light stats-only polling to keep CPU/RAM/flash impact negligible.
                let delay_ms = if is_openwrt {
                    if consecutive_errors >= 3 { 20_000 } else { 10_000 }
                } else if consecutive_errors >= 6 {
                    1500
                } else {
                    500
                };
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                delays.lock().await.flush(false, is_openwrt);
                let Some(child_arc) = weak_child.upgrade() else {
                    break;
                };
                let alive = {
                    let mut guard = child_arc.lock().await;
                    match guard.as_mut() {
                        Some(ch) => matches!(ch.try_wait(), Ok(None)),
                        None => false,
                    }
                };
                if !alive {
                    if !is_openwrt {
                        tracker
                            .lock()
                            .await
                            .flush_active_as_closed(Utc::now().timestamp_millis());
                    }
                    let mut st = stats.lock().await;
                    st.reset_active_watermarks();
                    let _ = st.flush_now();
                    break;
                }
                let res = http
                    .get(&url)
                    .header("Authorization", &auth_header)
                    .timeout(Duration::from_secs(2))
                    .send()
                    .await;
                match res {
                    Ok(resp) if resp.status().is_success() => {
                        if let Ok(val) = resp.json::<Value>().await {
                            consecutive_errors = 0;
                            let (download_total, upload_total, _, conns) =
                                parse_connections_payload(&val);
                            if !is_openwrt {
                                let now_ms = Utc::now().timestamp_millis();
                                tracker.lock().await.ingest(&conns, now_ms);
                            }
                            let mut st = stats.lock().await;
                            st.ingest(&conns, upload_total, download_total, is_openwrt);
                            st.flush_if_due(is_openwrt);
                        } else {
                            consecutive_errors = consecutive_errors.saturating_add(1);
                        }
                    }
                    _ => {
                        consecutive_errors = consecutive_errors.saturating_add(1);
                    }
                }
            }
        });
        if let Ok(mut guard) = self.tracker_task.lock() {
            *guard = Some(handle);
        }
    }

    async fn stop_connection_tracker(&self) {
        self.abort_tracker_task();
        self.delays.lock().await.flush(true, is_openwrt_runtime());
        self.conn_tracker
            .lock()
            .await
            .flush_active_as_closed(Utc::now().timestamp_millis());
        let mut st = self.traffic_stats.lock().await;
        st.reset_active_watermarks();
        let _ = st.flush_now();
    }

    pub async fn get_traffic_stats(&self, days: usize) -> TrafficStatsSnapshot {
        let is_openwrt = is_openwrt_runtime();
        self.traffic_stats.lock().await.snapshot(days, is_openwrt)
    }

    pub async fn traffic_range(&self, days: usize, end: Option<&str>) -> TrafficStatsSnapshot {
        self.traffic_stats.lock().await.range(days, end, is_openwrt_runtime())
    }

    pub async fn clear_traffic_stats(&self) -> Result<()> {
        self.traffic_stats.lock().await.clear()
    }

    pub async fn stop(&self) -> Result<()> {
        let _guard = self.lifecycle_lock.lock().await;
        self.stop_unlocked().await
    }

    async fn stop_unlocked(&self) -> Result<()> {
        self.stop_connection_tracker().await;
        *self.port_conflict.lock().await = None;
        let ctrl_info = self.active_ctrl.lock().await.take();
        let maybe_child = self.child.lock().await.take();
        if let Some(mut ch) = maybe_child {
            // Gracefully tear down TUN (Wintun / WFP strict-route / utunN / DNS) via controller API
            // BEFORE terminating the process — critical on Windows where TerminateProcess skips Go defers.
            if let Some((base_url, auth_header, true)) = ctrl_info {
                let patch_url = format!("{}/configs", base_url);
                let _ = self
                    .http
                    .patch(&patch_url)
                    .header("Authorization", auth_header)
                    .timeout(Duration::from_millis(1500))
                    .json(&serde_json::json!({ "tun": { "enable": false } }))
                    .send()
                    .await;
                tokio::time::sleep(Duration::from_millis(80)).await;
            }

            #[cfg(unix)]
            let pid = ch.id();
            let pid_file = store::runtime_dir().join("mihomo.pid");

            // Send graceful SIGTERM first on Unix so Mihomo cleanly restores TUN routes & DNS
            #[cfg(unix)]
            if let Some(p) = pid {
                let term_ok = std::process::Command::new("kill")
                    .args(["-TERM", &p.to_string()])
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);

                if term_ok {
                    let exited =
                        tokio::time::timeout(Duration::from_millis(1800), ch.wait()).await;
                    if exited.is_ok() {
                        let _ = std::fs::remove_file(&pid_file);
                        *self.started_at.lock().await = None;
                        *self.version.lock().await = None;
                        self.push_log("info", "Mihomo 内核已停止").await;
                        return Ok(());
                    }
                } else {
                    // On macOS, a setuid-root child raises EPERM when signaled by non-root GUI;
                    // terminate it via AppleScript instead of deadlocking on ch.wait().
                    #[cfg(target_os = "macos")]
                    {
                        let script = format!(
                            "do shell script \"kill -TERM {} 2>/dev/null || true\" with administrator privileges",
                            p
                        );
                        let _ = tokio::task::spawn_blocking(move || {
                            std::process::Command::new("osascript")
                                .args(["-e", &script])
                                .status()
                        })
                        .await;
                        let _ = tokio::time::timeout(Duration::from_millis(2000), ch.wait()).await;
                        let _ = std::fs::remove_file(&pid_file);
                        *self.started_at.lock().await = None;
                        *self.version.lock().await = None;
                        self.push_log("info", "Mihomo 内核已停止").await;
                        return Ok(());
                    }
                }
            }

            let _ = ch.kill().await;
            let _ = tokio::time::timeout(Duration::from_millis(1500), ch.wait()).await;
            let _ = std::fs::remove_file(&pid_file);
            *self.started_at.lock().await = None;
            *self.version.lock().await = None;
            self.push_log("info", "Mihomo 内核已停止").await;
        }
        Ok(())
    }

    pub async fn restart(&self, cfg: &AppConfig) -> Result<()> {
        let _guard = self.lifecycle_lock.lock().await;
        let had_tun = self.active_ctrl.lock().await.as_ref().is_some_and(|v| v.2);
        self.stop_unlocked().await?;
        tokio::time::sleep(Duration::from_millis(120)).await;
        self.start_checked(cfg, !had_tun).await
    }

    // Re-check the PID under the lifecycle lock to respect a manual stop/restart.
    pub async fn check_after_resume(
        &self, current: &Mutex<AppConfig>, pid: u32,
    ) -> Result<bool> {
        let cfg = &current.lock().await.clone();
        let Ok(_guard) = self.lifecycle_lock.try_lock() else { return Ok(false) };
        if self.is_running().await != (true, Some(pid)) { return Ok(false); }
        let mut controller_failed = false;
        for _ in 0..2 {
            controller_failed = self.fetch_version(cfg).await.is_err();
            if !controller_failed && (!cfg.settings.enable_tun ||
                crate::diagnostics::network::reachable().await != [false,false]) {
                return Ok(false);
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        if self.is_running().await != (true, Some(pid)) { return Ok(false); }
        // A subscription edit can finish while the probes run. Never replay the old
        // snapshot, and don't wait on a config writer that may need the lifecycle lock.
        let Ok(latest) = current.try_lock() else { return Ok(false) };
        if latest.settings.controller_port != cfg.settings.controller_port
            || latest.settings.enable_tun != cfg.settings.enable_tun {
            return Ok(false);
        }
        let cfg = &*latest;
        if controller_failed {
            self.push_log("warn", "换网或唤醒后控制接口无响应，重新启动内核").await;
            self.stop_unlocked().await?;
            self.start_unlocked(cfg).await?;
        } else {
            self.push_log("warn", "换网或唤醒后探测连续失败，重载当前 TUN 配置").await;
            self.reload_config(cfg).await?;
        }
        Ok(true)
    }

    pub async fn reload_config(&self, cfg: &AppConfig) -> Result<()> {
        config_gen::write_mihomo_config(cfg)?;
        let (running, _) = self.is_running().await;
        if !running {
            return Ok(());
        }

        let url = format!("{}/configs?force=true", Self::base_url(cfg));
        let body = serde_json::json!({
            "path": store::mihomo_config_path().display().to_string(),
            "payload": ""
        });
        let resp = self
            .http
            .put(&url)
            .header("Authorization", Self::auth_header(cfg))
            .json(&body)
            .send()
            .await
            .context("热重载请求失败")?;

        if !resp.status().is_success() {
            let txt = resp.text().await.unwrap_or_default();
            self.push_log("error", format!("热重载失败: {}", txt)).await;
            return Err(anyhow!("热重载失败: {}", txt));
        }

        *self.active_ctrl.lock().await = Some((
            Self::base_url(cfg),
            Self::auth_header(cfg),
            cfg.settings.enable_tun,
        ));
        self.push_log("info", "配置已热重载生效").await;
        self.verify_mixed_port_binding(cfg).await;
        self.spawn_provider_healthcheck_warmup(cfg);
        Ok(())
    }

    async fn fetch_runtime_mixed_port(&self, cfg: &AppConfig) -> Option<u16> {
        let url = format!("{}/configs", Self::base_url(cfg));
        let resp = self
            .http
            .get(&url)
            .header("Authorization", Self::auth_header(cfg))
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let val: Value = resp.json().await.ok()?;
        val.get("mixed-port")
            .and_then(|v| v.as_u64())
            .and_then(|p| u16::try_from(p).ok())
    }

    async fn verify_mixed_port_binding(&self, cfg: &AppConfig) {
        let expected = cfg.settings.mixed_port;
        if expected == 0 {
            *self.port_conflict.lock().await = None;
            return;
        }
        let Some(actual) = self.fetch_runtime_mixed_port(cfg).await else {
            return;
        };
        if actual == expected {
            *self.port_conflict.lock().await = None;
            return;
        }
        let own_pid = self.is_running().await.1;
        let owner = tokio::task::spawn_blocking(move || detect_tcp_port_owner(expected, own_pid))
            .await
            .ok()
            .flatten();
        let conflict = build_port_conflict(expected, actual, owner);
        self.push_log("warn", conflict.message.clone()).await;
        *self.port_conflict.lock().await = Some(conflict);
    }

    fn spawn_provider_healthcheck_warmup(&self, cfg: &AppConfig) {
        if is_openwrt_runtime() {
            return;
        }
        let base_url = Self::base_url(cfg);
        let auth_header = Self::auth_header(cfg);
        let http = self.http.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(350)).await;
            let url = format!("{}/providers/proxies", base_url);
            let Ok(resp) = http
                .get(&url)
                .header("Authorization", &auth_header)
                .timeout(Duration::from_secs(4))
                .send()
                .await
            else {
                return;
            };
            if !resp.status().is_success() {
                return;
            }
            let Ok(val) = resp.json::<Value>().await else {
                return;
            };
            let Some(providers) = val.get("providers").and_then(|v| v.as_object()) else {
                return;
            };
            for (name, p) in providers {
                let vtype = p
                    .get("vehicleType")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if !matches!(vtype, "File" | "HTTP") {
                    continue;
                }
                let hc_url = format!(
                    "{}/providers/proxies/{}/healthcheck",
                    base_url,
                    urlencoding::encode(name)
                );
                let _ = http
                    .get(&hc_url)
                    .header("Authorization", &auth_header)
                    .timeout(Duration::from_secs(12))
                    .send()
                    .await;
            }
        });
    }

    pub async fn patch_mode(&self, cfg: &AppConfig, mode: &str) -> Result<()> {
        let (running, _) = self.is_running().await;
        if !running {
            return Ok(());
        }
        let url = format!("{}/configs", Self::base_url(cfg));
        let resp = self
            .http
            .patch(&url)
            .header("Authorization", Self::auth_header(cfg))
            .json(&serde_json::json!({ "mode": mode }))
            .send()
            .await?;
        if !resp.status().is_success() {
            let txt = resp.text().await.unwrap_or_default();
            return Err(anyhow!("切换模式失败: {}", txt));
        }
        Ok(())
    }

    pub async fn fetch_version(&self, cfg: &AppConfig) -> Result<String> {
        let url = format!("{}/version", Self::base_url(cfg));
        let resp = self
            .http
            .get(&url)
            .header("Authorization", Self::auth_header(cfg))
            .timeout(Duration::from_secs(2))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(anyhow!("控制接口返回状态 {}", resp.status()));
        }
        let val: Value = resp.json().await?;
        let ver = val
            .get("version")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("控制接口未返回有效版本信息"))?
            .to_string();
        Ok(ver)
    }

    pub async fn get_proxies(&self, cfg: &AppConfig) -> Result<ProxiesOverview> {
        let (running, _) = self.is_running().await;
        let has_enabled_custom = cfg
            .custom_nodes
            .iter()
            .any(|n| n.enabled && !n.name.trim().is_empty());
        let has_active_sub = has_enabled_custom
            || if cfg.settings.use_client_rules {
                cfg.subscriptions.iter().any(|s| s.enabled)
            } else {
                !cfg.subscriptions.is_empty()
            };

        let fill_cached_sub_metadata =
            |counts: &mut HashMap<String, usize>,
             infos: &mut HashMap<String, SubscriptionTrafficInfo>| {
                for sub in &cfg.subscriptions {
                    let need_count = !counts.contains_key(&sub.id);
                    let need_info = !infos.contains_key(&sub.id);
                    if !need_count && !need_info {
                        continue;
                    }
                    if need_info {
                        if let Some(ref saved) = sub.traffic_info {
                            if saved.has_any_data() {
                                infos.insert(sub.id.clone(), saved.clone());
                            }
                        }
                    }
                    let still_need_info = !infos.contains_key(&sub.id);
                    if need_count || still_need_info {
                        let raw = store::read_provider_content(&sub.id);
                        if !raw.trim().is_empty() {
                            if need_count {
                                let cnt = sub_fetch::count_yaml_proxies(&raw);
                                if cnt > 0 {
                                    counts.insert(sub.id.clone(), cnt);
                                }
                            }
                            if still_need_info {
                                if let Some(parsed) =
                                    sub_fetch::extract_traffic_info_from_yaml(&raw)
                                {
                                    infos.insert(sub.id.clone(), parsed);
                                }
                            }
                        }
                    }
                }
            };

        let collect_cached_nodes = || -> (Vec<ProxyNodeItem>, Vec<FilteredNodeItem>) {
            let enabled_subs: Vec<_> = if cfg.settings.use_client_rules {
                cfg.subscriptions.iter().filter(|s| s.enabled).collect()
            } else {
                cfg.active_single_subscription()
                    .into_iter()
                    .collect()
            };
            let mut out = Vec::new();
            let mut filtered = Vec::new();
            let mut seen = std::collections::HashSet::new();
            let mut seen_filtered = std::collections::HashSet::new();
            for sub in &enabled_subs {
                let raw = store::read_provider_content(&sub.id);
                if raw.trim().is_empty() {
                    continue;
                }
                let Ok(serde_yaml::Value::Mapping(map)) =
                    serde_yaml::from_str::<serde_yaml::Value>(&raw)
                else {
                    continue;
                };
                let Some(serde_yaml::Value::Sequence(proxies)) =
                    map.get(&serde_yaml::Value::String("proxies".to_string()))
                else {
                    continue;
                };
                let prefix = if cfg.settings.use_client_rules {
                    config_gen::compute_provider_prefix(sub, enabled_subs.len())
                } else {
                    String::new()
                };
                for item in proxies {
                    let Some(m) = item.as_mapping() else {
                        continue;
                    };
                    let Some(raw_name) = m
                        .get(&serde_yaml::Value::String("name".to_string()))
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    let full_name = format!("{}{}", prefix, raw_name);
                    if cfg.settings.use_client_rules {
                        if let Some(reason) = config_gen::classify_node_filter(raw_name, &cfg.settings)
                            .or_else(|| config_gen::classify_node_filter(&full_name, &cfg.settings))
                        {
                            if seen_filtered.insert(full_name.clone()) {
                                filtered.push(FilteredNodeItem {
                                    name: full_name,
                                    provider: sub.name.clone(),
                                    reason,
                                });
                            }
                            continue;
                        }
                    }
                    if !seen.insert(full_name.clone()) {
                        continue;
                    }
                    let node_type = m
                        .get(&serde_yaml::Value::String("type".to_string()))
                        .and_then(|v| v.as_str())
                        .unwrap_or("Proxy")
                        .to_string();
                    out.push(ProxyNodeItem {
                        cached_at: None,
                        name: full_name,
                        node_type,
                        delay: None,
                        alive: true,
                        subscription_id: Some(sub.id.clone()),
                        subscription_name: Some(sub.name.clone()),
                        resolved_node: None,
                    });
                }
            }
            (out, filtered)
        };

        if !running || !has_active_sub {
            let mut provider_counts = HashMap::new();
            let mut subscription_infos = HashMap::new();
            fill_cached_sub_metadata(&mut provider_counts, &mut subscription_infos);
            let (cached_nodes, cached_filtered) = if has_active_sub {
                collect_cached_nodes()
            } else {
                (Vec::new(), Vec::new())
            };
            return Ok(ProxiesOverview {
                groups: Vec::new(),
                total_nodes: cached_nodes.len(),
                providers: provider_counts,
                subscription_infos,
                all_nodes: cached_nodes,
                filtered_nodes: cached_filtered,
            });
        }

        let url = format!("{}/proxies", Self::base_url(cfg));
        let val: Value = self
            .http
            .get(&url)
            .header("Authorization", Self::auth_header(cfg))
            .send()
            .await?
            .json()
            .await?;

        let mut proxies_map = val
            .get("proxies")
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();

        // Fetch provider node counts, real provider proxy metadata (type/delay/alive), and traffic quota info
        let mut provider_counts: HashMap<String, usize> = HashMap::new();
        let mut subscription_infos: HashMap<String, crate::models::SubscriptionTrafficInfo> =
            HashMap::new();
        let mut node_provider_map: HashMap<String, String> = HashMap::new();
        let mut provider_ordered_nodes: HashMap<String, Vec<String>> = HashMap::new();
        let prov_url = format!("{}/providers/proxies", Self::base_url(cfg));
        if let Ok(resp) = self
            .http
            .get(&prov_url)
            .header("Authorization", Self::auth_header(cfg))
            .send()
            .await
        {
            if let Ok(pval) = resp.json::<Value>().await {
                if let Some(pmap) = pval.get("providers").and_then(|v| v.as_object()) {
                    for (k, v) in pmap {
                        let vehicle = v
                            .get("vehicleType")
                            .and_then(|vt| vt.as_str())
                            .unwrap_or("");
                        let is_real_provider = vehicle == "HTTP" || vehicle == "File";
                        if let Some(arr) = v.get("proxies").and_then(|arr| arr.as_array()) {
                            if k != "default" {
                                provider_counts.insert(k.clone(), arr.len());
                            }
                            let ordered = if is_real_provider {
                                Some(provider_ordered_nodes.entry(k.clone()).or_default())
                            } else {
                                None
                            };
                            let mut ordered_ref = ordered;
                            for pobj in arr {
                                if let Some(pname) = pobj.get("name").and_then(|s| s.as_str()) {
                                    // Merge provider proxy nodes into proxies_map so type/delay/alive resolve properly
                                    let is_group = pobj.get("all").is_some();
                                    if !is_group && !proxies_map.contains_key(pname) {
                                        proxies_map.insert(pname.to_string(), pobj.clone());
                                    }
                                    if is_real_provider && !is_group {
                                        node_provider_map.insert(pname.to_string(), k.clone());
                                        if let Some(list) = ordered_ref.as_deref_mut() {
                                            list.push(pname.to_string());
                                        }
                                    }
                                }
                            }
                        }
                        if let Some(sinfo) = v.get("subscriptionInfo").and_then(|s| s.as_object()) {
                            let upload = sinfo
                                .get("Upload")
                                .or_else(|| sinfo.get("upload"))
                                .and_then(|n| n.as_u64())
                                .unwrap_or(0);
                            let download = sinfo
                                .get("Download")
                                .or_else(|| sinfo.get("download"))
                                .and_then(|n| n.as_u64())
                                .unwrap_or(0);
                            let total = sinfo
                                .get("Total")
                                .or_else(|| sinfo.get("total"))
                                .and_then(|n| n.as_u64())
                                .unwrap_or(0);
                            let expire = sinfo
                                .get("Expire")
                                .or_else(|| sinfo.get("expire"))
                                .and_then(|n| n.as_u64())
                                .unwrap_or(0);
                            if total > 0 || upload > 0 || download > 0 || expire > 0 {
                                subscription_infos.insert(
                                    k.clone(),
                                    SubscriptionTrafficInfo {
                                        upload,
                                        download,
                                        total,
                                        expire,
                                        remaining_bytes: None,
                                        source: Some("provider".to_string()),
                                    },
                                );
                            }
                        }
                    }
                }
            }
        }

        // Fill in persisted header traffic info, YAML info-node fallback, and cached node counts
        // for single-sub mode, local uploaded YAML files, and disabled subscriptions.
        fill_cached_sub_metadata(&mut provider_counts, &mut subscription_infos);

        let mut group_names: Vec<String> = Vec::new();

        if cfg.settings.mode == "global" && proxies_map.contains_key("GLOBAL") {
            group_names.push("GLOBAL".to_string());
        }

        if cfg.settings.use_client_rules {
            for cg in &cfg.proxy_groups {
                if proxies_map.contains_key(&cg.name) && !group_names.contains(&cg.name) {
                    group_names.push(cg.name.clone());
                }
            }
            for name in ["PROXY", "自动容灾", "主力自动", "备用自动"] {
                if proxies_map.contains_key(name) && !group_names.iter().any(|x| x == name) {
                    group_names.push(name.to_string());
                }
            }
        } else {
            let active_sub_id = cfg.active_single_subscription().map(|s| s.id.as_str());
            if let Some(sid) = active_sub_id {
                if let Some(custom_order) = cfg.settings.single_sub_group_orders.get(sid) {
                    for gname in custom_order {
                        let is_hidden = proxies_map
                            .get(gname)
                            .and_then(|v| v.get("hidden"))
                            .and_then(|h| h.as_bool())
                            .unwrap_or(false);
                        if proxies_map.contains_key(gname)
                            && !is_hidden
                            && !group_names.contains(gname)
                        {
                            group_names.push(gname.clone());
                        }
                    }
                }
            }
        }

        for (k, v) in &proxies_map {
            if k == "GLOBAL"
                || k == config_gen::PROBE_GROUP_NAME
                || k.starts_with("__MioRelay_")
                || group_names.contains(k)
            {
                continue;
            }
            if v.get("hidden").and_then(|h| h.as_bool()).unwrap_or(false) {
                continue;
            }
            if v.get("all").and_then(|a| a.as_array()).is_some() {
                group_names.push(k.clone());
            }
        }

        let test_url = cfg.settings.test_url.as_str();
        let extract_delay_and_alive = |nobj: Option<&Value>| -> (Option<u64>, bool) {
            let Some(o) = nobj else {
                return (None, true);
            };
            let o = delay_series(o, test_url);
            let alive = o.get("alive").and_then(|v| v.as_bool()).unwrap_or(true);
            let hist_last = o
                .get("history")
                .and_then(|v| v.as_array())
                .and_then(|arr| arr.last());
            if let Some(last) = hist_last {
                let d = last.get("delay").and_then(|v| v.as_u64()).filter(|&x| x > 0);
                return (d, alive && d.is_some());
            }
            (None, alive)
        };

        *self.node_providers.lock().await = node_provider_map.clone();

        let single = cfg.active_single_subscription();
        let custom_sources: HashMap<_, _> = cfg.custom_nodes.iter().filter(|n| n.enabled)
            .map(|n| {
                let chained = !n.dialer_proxy.as_deref().unwrap_or("").trim().is_empty();
                (n.name.trim(), if chained { "链式代理" } else { "自建节点" })
            }).collect();
        let sub_name_by_id: HashMap<&str, &str> = cfg
            .subscriptions
            .iter()
            .map(|s| (s.id.as_str(), s.name.as_str()))
            .collect();

        // Keep the controller's internal provider ID for health checks, but expose
        // the owning subscription ID to the picker, summaries and details.
        let node_source = |name: &str| -> (Option<String>, Option<String>) {
            if let Some(label) = custom_sources.get(name) {
                return (Some("__custom__".into()), Some((*label).into()));
            }
            if let Some(sub) = single {
                return (Some(sub.id.clone()), Some(sub.name.clone()));
            }
            let id = node_provider_map.get(name).cloned();
            let label = id.as_deref().and_then(|sid| sub_name_by_id.get(sid).copied());
            (id, label.map(str::to_owned))
        };

        let resolve_leaf_name = |start: &str| -> String {
            let mut cur = start;
            let mut seen = std::collections::HashSet::new();
            for _ in 0..8 {
                if !seen.insert(cur) {
                    break;
                }
                let Some(next) = proxies_map
                    .get(cur)
                    .and_then(|o| o.get("now"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                else {
                    break;
                };
                cur = next;
            }
            cur.to_string()
        };

        let mut groups = Vec::new();
        for gname in group_names {
            let Some(gobj) = proxies_map.get(&gname) else {
                continue;
            };
            let group_type = gobj
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or("Selector")
                .to_string();
            let now = gobj
                .get("now")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let resolved_now = now.as_deref().map(&resolve_leaf_name);

            let all = gobj
                .get("all")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();

            let mut nodes = Vec::with_capacity(all.len());
            for item in all {
                let Some(nname) = item.as_str() else {
                    continue;
                };
                let nobj = proxies_map.get(nname);
                let node_type = nobj
                    .and_then(|o| o.get("type"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("Proxy")
                    .to_string();
                let is_group_item = nobj.and_then(|o| o.get("all")).is_some();
                let resolved_node = if is_group_item {
                    let leaf = resolve_leaf_name(nname);
                    if leaf != nname { Some(leaf) } else { None }
                } else {
                    None
                };
                let (mut delay, mut alive) = extract_delay_and_alive(nobj);
                if delay.is_none() {
                    if let Some(ref leaf) = resolved_node {
                        let (leaf_delay, leaf_alive) =
                            extract_delay_and_alive(proxies_map.get(leaf.as_str()));
                        if leaf_delay.is_some() {
                            delay = leaf_delay;
                            alive = leaf_alive;
                        }
                    }
                }
                let (subscription_id, subscription_name) = if is_group_item || matches!(
                    node_type.as_str(), "Direct" | "Reject" | "RejectDrop" | "Pass" | "PassRule" | "Compatible"
                ) {
                    (None, None)
                } else {
                    node_source(nname)
                };

                nodes.push(ProxyNodeItem {
                    cached_at: None,
                    name: nname.to_string(),
                    node_type,
                    delay,
                    alive,
                    subscription_id,
                    subscription_name,
                    resolved_node,
                });
            }

            groups.push(ProxyGroupItem {
                name: gname,
                group_type,
                now,
                resolved_now,
                nodes,
            });
        }

        let mut all_nodes: Vec<ProxyNodeItem> = Vec::new();
        let mut seen_all_nodes: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        let mut filtered_nodes: Vec<FilteredNodeItem> = Vec::new();
        let mut seen_filtered_nodes: std::collections::HashSet<String> =
            std::collections::HashSet::new();

        let apply_client_node_filter = cfg.settings.use_client_rules
            || single
                .map(|s| provider_ordered_nodes.contains_key(&s.id))
                .unwrap_or(false);

        let mut push_physical_node = |nname: &str, provider_label: &str| {
            let nobj = proxies_map.get(nname);
            let node_type = nobj
                .and_then(|o| o.get("type"))
                .and_then(|v| v.as_str())
                .unwrap_or("Proxy")
                .to_string();
            if matches!(
                node_type.as_str(),
                "Direct"
                    | "Reject"
                    | "RejectDrop"
                    | "Pass"
                    | "PassRule"
                    | "Compatible"
                    | "Selector"
                    | "URLTest"
                    | "Fallback"
                    | "LoadBalance"
                    | "Relay"
            ) {
                return;
            }
            if apply_client_node_filter {
                if let Some(reason) = config_gen::classify_node_filter(nname, &cfg.settings) {
                    if seen_filtered_nodes.insert(nname.to_string()) {
                        filtered_nodes.push(FilteredNodeItem {
                            name: nname.to_string(),
                            provider: provider_label.to_string(),
                            reason,
                        });
                    }
                    return;
                }
            }
            if !seen_all_nodes.insert(nname.to_string()) {
                return;
            }
            let (delay, alive) = extract_delay_and_alive(nobj);
            let (subscription_id, subscription_name) = node_source(nname);
            all_nodes.push(ProxyNodeItem {
                cached_at: None,
                name: nname.to_string(),
                node_type,
                delay,
                alive,
                subscription_id,
                subscription_name,
                resolved_node: None,
            });
        };

        // Preserve configured subscription ordering for the node picker
        for sub in &cfg.subscriptions {
            if let Some(list) = provider_ordered_nodes.get(&sub.id) {
                for nname in list {
                    push_physical_node(nname, &sub.name);
                }
            }
        }
        for (pid, list) in &provider_ordered_nodes {
            let label = sub_name_by_id.get(pid.as_str()).copied().unwrap_or(pid.as_str());
            for nname in list {
                push_physical_node(nname, label);
            }
        }
        // Exclusive profiles can mix top-level proxies and external providers.
        if single.is_some() || provider_ordered_nodes.is_empty() {
            let single_label = single.map(|s| s.name.as_str()).unwrap_or("");
            for (name, entry) in &proxies_map {
                if entry.get("all").is_none() && !custom_sources.contains_key(name.as_str()) {
                    push_physical_node(name, single_label);
                }
            }
        }
        drop(push_physical_node);

        // Prepend enabled custom / chained nodes in all_nodes for group picker & radar
        let mut custom_all_nodes = Vec::new();
        for cn in &cfg.custom_nodes {
            let nm = cn.name.trim();
            if cn.enabled && !nm.is_empty() && proxies_map.contains_key(nm) {
                if seen_all_nodes.insert(nm.to_string()) {
                    let nobj = proxies_map.get(nm);
                    let node_type = nobj
                        .and_then(|o| o.get("type"))
                        .and_then(|v| v.as_str())
                        .unwrap_or(&cn.protocol)
                        .to_string();
                    let (delay, alive) = extract_delay_and_alive(nobj);
                    custom_all_nodes.push(ProxyNodeItem {
                        cached_at: None,
                        name: nm.to_string(),
                        node_type,
                        delay,
                        alive,
                        subscription_id: Some("__custom__".to_string()),
                        subscription_name: Some(
                            if cn.dialer_proxy.as_deref().unwrap_or("").trim().is_empty() {
                                "自建节点".to_string()
                            } else {
                                "链式代理".to_string()
                            },
                        ),
                        resolved_node: None,
                    });
                }
            }
        }
        if !custom_all_nodes.is_empty() {
            custom_all_nodes.extend(all_nodes);
            all_nodes = custom_all_nodes;
        }

        let total_nodes = proxies_map
            .values()
            .filter(|v| {
                v.get("all").is_none()
                    && !matches!(
                        v.get("type").and_then(|t| t.as_str()),
                        Some("Direct" | "Reject" | "RejectDrop" | "Pass" | "PassRule" | "Compatible")
                    )
            })
            .count();

        let mut result = ProxiesOverview {
            groups,
            total_nodes,
            providers: provider_counts,
            subscription_infos,
            all_nodes,
            filtered_nodes,
        };
        self.delays.lock().await.restore(cfg, &mut result, &node_provider_map);
        Ok(result)
    }

    pub async fn select_proxy(&self, cfg: &AppConfig, group: &str, name: &str) -> Result<()> {
        let url = format!(
            "{}/proxies/{}",
            Self::base_url(cfg),
            urlencoding::encode(group)
        );
        let resp = self
            .http
            .put(&url)
            .header("Authorization", Self::auth_header(cfg))
            .json(&serde_json::json!({ "name": name }))
            .send()
            .await?;
        if !resp.status().is_success() {
            let txt = resp.text().await.unwrap_or_default();
            return Err(anyhow!("切换节点失败: {}", txt));
        }
        Ok(())
    }

    pub async fn acquire_probe_lock(&self) -> tokio::sync::OwnedMutexGuard<()> {
        self.probe_lock.clone().lock_owned().await
    }

    pub async fn select_probe_node(&self, cfg: &AppConfig, node_name: &str) -> Result<()> {
        self.select_proxy(cfg, config_gen::PROBE_GROUP_NAME, node_name)
            .await
    }

    pub async fn fetch_raw_proxies(
        &self,
        cfg: &AppConfig,
    ) -> Result<serde_json::Map<String, Value>> {
        let (running, _) = self.is_running().await;
        if !running {
            return Ok(serde_json::Map::new());
        }
        let url = format!("{}/proxies", Self::base_url(cfg));
        let val: Value = self
            .http
            .get(&url)
            .header("Authorization", Self::auth_header(cfg))
            .timeout(Duration::from_secs(4))
            .send()
            .await?
            .json()
            .await?;
        Ok(val
            .get("proxies")
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default())
    }

    /// Only fetch the requested node's measurements when its details are opened.
    /// Never expose raw provider records or test URLs to the frontend.
    pub async fn node_details(&self, cfg: &AppConfig, name: &str) -> Value {
        let bytes = self.traffic_stats.lock().await.node_bytes(name);
        let mut history = Vec::new();
        if self.is_running().await.0 && !name.is_empty() {
            let provider = self.node_providers.lock().await.get(name).cloned();
            let path = match &provider {
                Some(id) => format!("providers/proxies/{}", urlencoding::encode(id)),
                None => format!("proxies/{}", urlencoding::encode(name)),
            };
            let response = self.http.get(format!("{}/{}", Self::base_url(cfg), path))
                .header("Authorization", Self::auth_header(cfg))
                .timeout(Duration::from_secs(4)).send().await;
            if let Ok(resp) = response {
                if let Ok(data) = resp.json::<Value>().await {
                    let node = if provider.is_some() {
                        data["proxies"].as_array().and_then(|nodes| {
                            nodes.iter().find(|n| n["name"].as_str() == Some(name))
                        })
                    } else {
                        Some(&data)
                    };
                    if let Some(node) = node {
                        history = delay_history(node, &cfg.settings.test_url);
                    }
                }
            }
        }
        serde_json::json!({"bytes": bytes, "history": history})
    }

    pub async fn test_group_delay(
        &self,
        cfg: &AppConfig,
        group: &str,
    ) -> Result<HashMap<String, u64>> {
        let url = format!(
            "{}/group/{}/delay?url={}&timeout=5000",
            Self::base_url(cfg),
            urlencoding::encode(group),
            urlencoding::encode(&cfg.settings.test_url)
        );
        let resp = self
            .http
            .get(&url)
            .header("Authorization", Self::auth_header(cfg))
            .timeout(Duration::from_secs(16))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Ok(HashMap::new());
        }
        let map: HashMap<String, u64> = resp.json().await.unwrap_or_default();
        let providers = self.node_providers.lock().await;
        let mut cache = self.delays.lock().await;
        for (name, &ms) in &map {
            cache.record(cfg, name, providers.get(name).map(String::as_str), (ms > 0).then_some(ms));
        }
        Ok(map)
    }

    async fn refresh_node_provider_map(&self, cfg: &AppConfig) -> HashMap<String, String> {
        let mut map = HashMap::new();
        let prov_url = format!("{}/providers/proxies", Self::base_url(cfg));
        if let Ok(resp) = self
            .http
            .get(&prov_url)
            .header("Authorization", Self::auth_header(cfg))
            .timeout(Duration::from_secs(5))
            .send()
            .await
        {
            if let Ok(pval) = resp.json::<Value>().await {
                if let Some(pmap) = pval.get("providers").and_then(|v| v.as_object()) {
                    for (k, v) in pmap {
                        let vehicle = v
                            .get("vehicleType")
                            .and_then(|vt| vt.as_str())
                            .unwrap_or("");
                        if vehicle != "HTTP" && vehicle != "File" {
                            continue;
                        }
                        if let Some(arr) = v.get("proxies").and_then(|arr| arr.as_array()) {
                            for pobj in arr {
                                if pobj.get("all").is_some() {
                                    continue;
                                }
                                if let Some(pname) = pobj.get("name").and_then(|s| s.as_str()) {
                                    map.insert(pname.to_string(), k.clone());
                                }
                            }
                        }
                    }
                }
            }
        }
        *self.node_providers.lock().await = map.clone();
        map
    }

    async fn fetch_provider_node_delay(
        &self,
        cfg: &AppConfig,
        provider: &str,
        name: &str,
        timeout_ms: u64,
    ) -> Result<(reqwest::StatusCode, Option<u64>)> {
        let clamped_timeout = timeout_ms.clamp(1000, 15000);
        let url = format!(
            "{}/providers/proxies/{}/{}/healthcheck?url={}&timeout={}",
            Self::base_url(cfg),
            urlencoding::encode(provider),
            urlencoding::encode(name),
            urlencoding::encode(&cfg.settings.test_url),
            clamped_timeout
        );
        let http_timeout = Duration::from_millis(clamped_timeout + 2000);
        let resp = self
            .http
            .get(&url)
            .header("Authorization", Self::auth_header(cfg))
            .timeout(http_timeout)
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            return Ok((status, None));
        }
        let val: Value = resp.json().await.unwrap_or(Value::Null);
        Ok((
            status,
            val.get("delay").and_then(|d| d.as_u64()).filter(|&d| d > 0),
        ))
    }

    pub async fn test_proxy_delay(&self, cfg: &AppConfig, name: &str) -> Result<Option<u64>> {
        self.test_proxy_delay_with_opts(cfg, name, 5000, true).await
    }

    pub async fn test_proxy_delay_with_opts(
        &self,
        cfg: &AppConfig,
        name: &str,
        timeout_ms: u64,
        retry: bool,
    ) -> Result<Option<u64>> {
        let mut result = self.test_proxy_delay_once(cfg, name, timeout_ms).await;
        if retry
            && (matches!(result, Ok(None))
                || result
                    .as_ref()
                    .err()
                    .and_then(|e| e.downcast_ref::<reqwest::Error>())
                    .is_some_and(|e| e.is_timeout()))
        {
            tokio::time::sleep(Duration::from_millis(300)).await;
            result = self.test_proxy_delay_once(cfg, name, timeout_ms).await;
        }
        if let Ok(ms) = result {
            let provider = self.node_providers.lock().await.get(name).cloned();
            self.delays.lock().await.record(cfg, name, provider.as_deref(), ms);
        }
        result
    }

    async fn test_proxy_delay_once(
        &self,
        cfg: &AppConfig,
        name: &str,
        timeout_ms: u64,
    ) -> Result<Option<u64>> {
        let clamped_timeout = timeout_ms.clamp(1000, 15000);
        let http_timeout = Duration::from_millis(clamped_timeout + 2000);
        let cached_provider = self.node_providers.lock().await.get(name).cloned();
        if let Some(provider) = cached_provider {
            match self
                .fetch_provider_node_delay(cfg, &provider, name, clamped_timeout)
                .await
            {
                Ok((status, delay)) if status != reqwest::StatusCode::NOT_FOUND => return Ok(delay),
                Err(e) => return Err(e),
                _ => {
                    let refreshed = self.refresh_node_provider_map(cfg).await;
                    if let Some(next_prov) = refreshed.get(name) {
                        if let Ok((_, delay)) = self
                            .fetch_provider_node_delay(cfg, next_prov, name, clamped_timeout)
                            .await
                        {
                            return Ok(delay);
                        }
                    }
                }
            }
        }

        let url = format!(
            "{}/proxies/{}/delay?url={}&timeout={}",
            Self::base_url(cfg),
            urlencoding::encode(name),
            urlencoding::encode(&cfg.settings.test_url),
            clamped_timeout
        );
        let resp = self
            .http
            .get(&url)
            .header("Authorization", Self::auth_header(cfg))
            .timeout(http_timeout)
            .send()
            .await?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            let refreshed = self.refresh_node_provider_map(cfg).await;
            if let Some(provider) = refreshed.get(name) {
                if let Ok((_, delay)) = self
                    .fetch_provider_node_delay(cfg, provider, name, clamped_timeout)
                    .await
                {
                    return Ok(delay);
                }
            }
            return Ok(None);
        }
        if !resp.status().is_success() {
            return Ok(None);
        }
        let val: Value = resp.json().await.unwrap_or(Value::Null);
        Ok(val.get("delay").and_then(|d| d.as_u64()).filter(|&d| d > 0))
    }

    pub async fn refresh_providers(&self, cfg: &AppConfig) -> Result<usize> {
        let (running, _) = self.is_running().await;
        if !running {
            return Ok(0);
        }
        let prov_url = format!("{}/providers/proxies", Self::base_url(cfg));
        let val: Value = self
            .http
            .get(&prov_url)
            .header("Authorization", Self::auth_header(cfg))
            .send()
            .await?
            .json()
            .await?;

        let mut updated = 0usize;
        if let Some(pmap) = val.get("providers").and_then(|v| v.as_object()) {
            for (name, obj) in pmap {
                let vehicle = obj
                    .get("vehicleType")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if vehicle == "HTTP" || vehicle == "File" {
                    let put_url = format!(
                        "{}/providers/proxies/{}",
                        Self::base_url(cfg),
                        urlencoding::encode(name)
                    );
                    if let Ok(r) = self
                        .http
                        .put(&put_url)
                        .header("Authorization", Self::auth_header(cfg))
                        .timeout(Duration::from_secs(20))
                        .send()
                        .await
                    {
                        if r.status().is_success() {
                            updated += 1;
                        }
                    }
                }
            }
        }
        self.push_log("info", format!("已刷新 {} 个订阅提供者", updated))
            .await;
        Ok(updated)
    }

    pub async fn refresh_single_provider(&self, cfg: &AppConfig, name: &str) -> Result<bool> {
        let (running, _) = self.is_running().await;
        if !running {
            return Ok(false);
        }
        let put_url = format!(
            "{}/providers/proxies/{}",
            Self::base_url(cfg),
            urlencoding::encode(name)
        );
        let resp = self
            .http
            .put(&put_url)
            .header("Authorization", Self::auth_header(cfg))
            .timeout(Duration::from_secs(20))
            .send()
            .await?;
        Ok(resp.status().is_success())
    }

    pub async fn get_rule_providers(
        &self,
        cfg: &AppConfig,
    ) -> Result<Vec<crate::models::RuleProviderItem>> {
        let (running, _) = self.is_running().await;
        if !running {
            return Ok(Vec::new());
        }
        let url = format!("{}/providers/rules", Self::base_url(cfg));
        let resp = self
            .http
            .get(&url)
            .header("Authorization", Self::auth_header(cfg))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Ok(Vec::new());
        }
        let val: Value = resp.json().await.unwrap_or(Value::Null);
        let mut out = Vec::new();
        if let Some(pmap) = val.get("providers").and_then(|v| v.as_object()) {
            for (name, obj) in pmap {
                out.push(crate::models::RuleProviderItem {
                    name: name.clone(),
                    behavior: obj
                        .get("behavior")
                        .and_then(|v| v.as_str())
                        .unwrap_or("domain")
                        .to_string(),
                    rule_count: obj
                        .get("ruleCount")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as usize,
                    updated_at: obj
                        .get("updatedAt")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_string()),
                    vehicle_type: obj
                        .get("vehicleType")
                        .and_then(|v| v.as_str())
                        .unwrap_or("HTTP")
                        .to_string(),
                });
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    pub async fn update_rule_provider(&self, cfg: &AppConfig, name: &str) -> Result<()> {
        let (running, _) = self.is_running().await;
        if !running {
            return Err(anyhow!("Mihomo 内核未运行"));
        }
        let url = format!(
            "{}/providers/rules/{}",
            Self::base_url(cfg),
            urlencoding::encode(name)
        );
        let resp = self
            .http
            .put(&url)
            .header("Authorization", Self::auth_header(cfg))
            .timeout(Duration::from_secs(20))
            .send()
            .await?;
        if !resp.status().is_success() {
            let txt = resp.text().await.unwrap_or_default();
            return Err(anyhow!("更新规则集失败: {}", txt));
        }
        self.push_log("info", format!("已更新规则集 {}", name)).await;
        Ok(())
    }

    pub async fn get_traffic_once(&self, cfg: &AppConfig) -> TrafficSnapshot {
        let (running, _) = self.is_running().await;
        if !running {
            return TrafficSnapshot::default();
        }
        let url = format!("{}/traffic", Self::base_url(cfg));
        let fut = async {
            let mut resp = self
                .http
                .get(&url)
                .header("Authorization", Self::auth_header(cfg))
                .send()
                .await
                .ok()?;
            let mut buf = Vec::new();
            while let Ok(Some(chunk)) = resp.chunk().await {
                buf.extend_from_slice(&chunk);
                if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                    let line = String::from_utf8_lossy(&buf[..pos]);
                    if let Ok(snap) = serde_json::from_str::<TrafficSnapshot>(line.trim()) {
                        return Some(snap);
                    }
                    buf.drain(..=pos);
                }
            }
            None
        };

        tokio::time::timeout(Duration::from_millis(1600), fut)
            .await
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    pub async fn get_connections(&self, cfg: &AppConfig) -> Result<ConnectionsSnapshot> {
        let (running, pid) = self.is_running().await;
        if !running {
            let closed_connections = self.conn_tracker.lock().await.snapshot_closed();
            return Ok(ConnectionsSnapshot {
                closed_connections,
                ..ConnectionsSnapshot::default()
            });
        }
        let url = format!("{}/connections", Self::base_url(cfg));
        let val: Value = self
            .http
            .get(&url)
            .header("Authorization", Self::auth_header(cfg))
            .timeout(Duration::from_secs(3))
            .send()
            .await?
            .json()
            .await?;

        let (download_total, upload_total, raw_memory, connections) =
            parse_connections_payload(&val);
        let memory = if raw_memory > 0 {
            raw_memory
        } else if let Some(p) = pid {
            tokio::task::spawn_blocking(move || read_process_rss_bytes(p))
                .await
                .ok()
                .flatten()
                .unwrap_or(0)
        } else {
            0
        };

        let closed_connections = if is_openwrt_runtime() {
            Vec::new()
        } else {
            let now_ms = Utc::now().timestamp_millis();
            let mut tracker = self.conn_tracker.lock().await;
            tracker.ingest(&connections, now_ms);
            tracker.snapshot_closed()
        };

        Ok(ConnectionsSnapshot {
            download_total,
            upload_total,
            memory,
            connections,
            closed_connections,
        })
    }

    pub async fn close_connection(&self, cfg: &AppConfig, id: &str) -> Result<()> {
        let url = format!(
            "{}/connections/{}",
            Self::base_url(cfg),
            urlencoding::encode(id)
        );
        let resp = self
            .http
            .delete(&url)
            .header("Authorization", Self::auth_header(cfg))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(anyhow!("断开连接失败"));
        }
        Ok(())
    }

    pub async fn close_all_connections(&self, cfg: &AppConfig) -> Result<()> {
        let (running, _) = self.is_running().await;
        if !running {
            return Ok(());
        }
        let url = format!("{}/connections", Self::base_url(cfg));
        let resp = self
            .http
            .delete(&url)
            .header("Authorization", Self::auth_header(cfg))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(anyhow!("断开全部连接失败"));
        }
        self.push_log("info", "已断开所有活跃连接").await;
        Ok(())
    }

    /// Surgically closes only active connections whose outbound chain traverses `group_name`,
    /// leaving DIRECT and unrelated proxy groups untouched.
    pub async fn close_connections_by_group(
        &self,
        cfg: &AppConfig,
        group_name: &str,
    ) -> Result<usize> {
        let (running, _) = self.is_running().await;
        if !running || group_name.trim().is_empty() {
            return Ok(0);
        }
        let snap = self.get_connections(cfg).await?;
        let target_ids: Vec<String> = snap
            .connections
            .into_iter()
            .filter(|c| c.chains.iter().any(|ch| ch == group_name))
            .map(|c| c.id)
            .collect();
        if target_ids.is_empty() {
            return Ok(0);
        }

        let base = Self::base_url(cfg);
        let auth = Self::auth_header(cfg);
        let mut closed = 0usize;
        for chunk in target_ids.chunks(12) {
            let mut handles = Vec::with_capacity(chunk.len());
            for id in chunk {
                let http = self.http.clone();
                let url = format!("{}/connections/{}", base, urlencoding::encode(id));
                let auth_h = auth.clone();
                handles.push(tokio::spawn(async move {
                    http.delete(&url)
                        .header("Authorization", auth_h)
                        .timeout(Duration::from_secs(2))
                        .send()
                        .await
                        .map(|r| r.status().is_success())
                        .unwrap_or(false)
                }));
            }
            for h in handles {
                if matches!(h.await, Ok(true)) {
                    closed += 1;
                }
            }
        }
        if closed > 0 {
            self.push_log(
                "info",
                format!("已精准断开分组「{}」下 {} 条旧连接，立即生效新节点", group_name, closed),
            )
            .await;
        }
        Ok(closed)
    }

    /// Surgically closes only active connections originating from `cidr_or_ip` (e.g. a LAN device
    /// whose OpenWrt device policy was changed), leaving all other LAN devices untouched.
    pub async fn close_connections_by_source_ip(
        &self,
        cfg: &AppConfig,
        cidr_or_ip: &str,
    ) -> Result<usize> {
        let (running, _) = self.is_running().await;
        if !running || cidr_or_ip.trim().is_empty() {
            return Ok(0);
        }
        let snap = self.get_connections(cfg).await?;
        let target_ids: Vec<String> = snap
            .connections
            .into_iter()
            .filter(|c| crate::models::ip_matches_cidr(&c.source_ip, cidr_or_ip))
            .map(|c| c.id)
            .collect();
        if target_ids.is_empty() {
            return Ok(0);
        }

        let base = Self::base_url(cfg);
        let auth = Self::auth_header(cfg);
        let mut closed = 0usize;
        for chunk in target_ids.chunks(12) {
            let mut handles = Vec::with_capacity(chunk.len());
            for id in chunk {
                let http = self.http.clone();
                let url = format!("{}/connections/{}", base, urlencoding::encode(id));
                let auth_h = auth.clone();
                handles.push(tokio::spawn(async move {
                    http.delete(&url)
                        .header("Authorization", auth_h)
                        .timeout(Duration::from_secs(2))
                        .send()
                        .await
                        .map(|r| r.status().is_success())
                        .unwrap_or(false)
                }));
            }
            for h in handles {
                if matches!(h.await, Ok(true)) {
                    closed += 1;
                }
            }
        }
        if closed > 0 {
            self.push_log(
                "info",
                format!(
                    "已精准断开设备「{}」的 {} 条旧连接，立即生效新设备策略",
                    cidr_or_ip, closed
                ),
            )
            .await;
        }
        Ok(closed)
    }
}

fn detect_log_level(line: &str) -> String {
    let lower = line.to_lowercase();
    if lower.contains("level=error") || lower.contains("level=fatal") || lower.contains("error") {
        "error".to_string()
    } else if lower.contains("level=warning") || lower.contains("warn") {
        "warn".to_string()
    } else if lower.contains("level=debug") || lower.contains("[debug]") {
        "debug".to_string()
    } else {
        "info".to_string()
    }
}

async fn cleanup_stale_runtime_processes(runtime_dir: PathBuf) -> usize {
    tokio::task::spawn_blocking(move || cleanup_stale_runtime_processes_sync(&runtime_dir))
        .await
        .unwrap_or(0)
}

fn cleanup_stale_runtime_processes_sync(runtime_dir: &std::path::Path) -> usize {
    let self_pid = std::process::id();
    let pid_file = runtime_dir.join("mihomo.pid");
    let runtime_str = runtime_dir.to_string_lossy().to_string();

    #[cfg(target_os = "linux")]
    {
        let mut stale_pids: Vec<u32> = Vec::new();
        if let Ok(entries) = std::fs::read_dir("/proc") {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Ok(pid) = name.to_string_lossy().parse::<u32>() else {
                    continue;
                };
                if pid == self_pid {
                    continue;
                }
                let Ok(raw) = std::fs::read(entry.path().join("cmdline")) else {
                    continue;
                };
                if raw.is_empty() {
                    continue;
                }
                let args: Vec<String> = raw
                    .split(|&b| b == 0)
                    .filter(|s| !s.is_empty())
                    .map(|s| String::from_utf8_lossy(s).into_owned())
                    .collect();
                let is_mihomo = args.first().map(|a| {
                    std::path::Path::new(a)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.starts_with("mihomo"))
                        .unwrap_or(false)
                }).unwrap_or(false);
                let same_runtime = args.windows(2).any(|w| w[0] == "-d" && w[1] == runtime_str);
                if is_mihomo && same_runtime {
                    stale_pids.push(pid);
                }
            }
        }

        if !stale_pids.is_empty() {
            for &pid in &stale_pids {
                let _ = std::process::Command::new("kill")
                    .args(["-TERM", &pid.to_string()])
                    .status();
            }
            for _ in 0..8 {
                if stale_pids
                    .iter()
                    .all(|pid| !std::path::Path::new(&format!("/proc/{}", pid)).exists())
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            for &pid in &stale_pids {
                if std::path::Path::new(&format!("/proc/{}", pid)).exists() {
                    let _ = std::process::Command::new("kill")
                        .args(["-KILL", &pid.to_string()])
                        .status();
                }
            }
        }
        let _ = std::fs::remove_file(&pid_file);
        stale_pids.len()
    }

    #[cfg(target_os = "macos")]
    {
        let mut stale_pids: Vec<u32> = Vec::new();
        let needle = format!("-d {}", runtime_str);
        if let Ok(out) = std::process::Command::new("ps")
            .args(["-axww", "-o", "pid=,command="])
            .output()
        {
            if out.status.success() {
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    let trimmed = line.trim();
                    let Some((pid_str, cmd)) = trimmed.split_once(char::is_whitespace) else {
                        continue;
                    };
                    let Ok(pid) = pid_str.trim().parse::<u32>() else {
                        continue;
                    };
                    if pid == self_pid {
                        continue;
                    }
                    let cmd = cmd.trim();
                    let exe_is_mihomo = cmd
                        .split_whitespace()
                        .next()
                        .and_then(|a0| std::path::Path::new(a0).file_name())
                        .and_then(|n| n.to_str())
                        .map(|n| n.starts_with("mihomo"))
                        .unwrap_or(false);
                    let matches_runtime = cmd.find(&needle).map(|idx| {
                        let after = &cmd[idx + needle.len()..];
                        after.is_empty() || after.starts_with(char::is_whitespace)
                    }).unwrap_or(false);
                    if exe_is_mihomo && matches_runtime {
                        stale_pids.push(pid);
                    }
                }
            }
        }
        let is_alive = |pid: u32| -> bool {
            std::process::Command::new("ps")
                .args(["-p", &pid.to_string(), "-o", "pid="])
                .output()
                .map(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty())
                .unwrap_or(false)
        };
        let mut cleaned = 0usize;
        if !stale_pids.is_empty() {
            let mut needs_admin: Vec<u32> = Vec::new();
            for &pid in &stale_pids {
                let ok = std::process::Command::new("kill")
                    .args(["-TERM", &pid.to_string()])
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                if !ok && is_alive(pid) {
                    needs_admin.push(pid);
                }
            }
            if !needs_admin.is_empty() {
                let pid_list = needs_admin
                    .iter()
                    .map(|p| p.to_string())
                    .collect::<Vec<_>>()
                    .join(" ");
                let script = format!(
                    "do shell script \"kill -TERM {} 2>/dev/null || true\" with administrator privileges",
                    pid_list
                );
                let _ = std::process::Command::new("osascript")
                    .args(["-e", &script])
                    .status();
            }
            std::thread::sleep(Duration::from_millis(350));
            for &pid in &stale_pids {
                if is_alive(pid) {
                    let _ = std::process::Command::new("kill")
                        .args(["-KILL", &pid.to_string()])
                        .status();
                    std::thread::sleep(Duration::from_millis(80));
                }
                if !is_alive(pid) {
                    cleaned += 1;
                }
            }
        }
        let _ = std::fs::remove_file(&pid_file);
        cleaned
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let escaped_dir = runtime_str.replace('\'', "''");
        let ps_script = format!(
            "$d='{}'; Get-CimInstance Win32_Process -Filter \"Name LIKE 'mihomo%'\" | Where-Object {{ $_.CommandLine -and $_.CommandLine.IndexOf($d, [System.StringComparison]::OrdinalIgnoreCase) -ge 0 }} | ForEach-Object {{ $_.ProcessId }}",
            escaped_dir
        );
        let mut stale_pids: Vec<u32> = Vec::new();
        if let Ok(out) = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &ps_script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            if out.status.success() {
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    if let Ok(pid) = line.trim().parse::<u32>() {
                        if pid != self_pid && !stale_pids.contains(&pid) {
                            stale_pids.push(pid);
                        }
                    }
                }
            }
        }
        let mut cleaned = 0usize;
        for pid in stale_pids {
            if std::process::Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/F"])
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
            {
                cleaned += 1;
            }
        }
        let _ = std::fs::remove_file(&pid_file);
        cleaned
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = (self_pid, pid_file, runtime_str);
        0
    }
}

fn read_process_rss_bytes(pid: u32) -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let txt = std::fs::read_to_string(format!("/proc/{}/status", pid)).ok()?;
        for line in txt.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
                return Some(kb * 1024);
            }
        }
        None
    }

    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let kb: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
        Some(kb * 1024)
    }

    #[cfg(target_os = "windows")]
    {
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        const INVALID_HANDLE_VALUE: isize = -1;

        #[repr(C)]
        #[allow(dead_code)]
        struct ProcessMemoryCounters {
            cb: u32,
            page_fault_count: u32,
            peak_working_set_size: usize,
            working_set_size: usize,
            quota_peak_paged_pool_usage: usize,
            quota_paged_pool_usage: usize,
            quota_peak_non_paged_pool_usage: usize,
            quota_non_paged_pool_usage: usize,
            pagefile_usage: usize,
            peak_pagefile_usage: usize,
        }

        #[link(name = "kernel32")]
        extern "system" {
            fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32)
                -> isize;
            fn K32GetProcessMemoryInfo(
                process: isize,
                ppsmem_counters: *mut ProcessMemoryCounters,
                cb: u32,
            ) -> i32;
            fn CloseHandle(h_object: isize) -> i32;
        }

        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle == 0 || handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut mem = ProcessMemoryCounters {
            cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
            page_fault_count: 0,
            peak_working_set_size: 0,
            working_set_size: 0,
            quota_peak_paged_pool_usage: 0,
            quota_paged_pool_usage: 0,
            quota_peak_non_paged_pool_usage: 0,
            quota_non_paged_pool_usage: 0,
            pagefile_usage: 0,
            peak_pagefile_usage: 0,
        };
        let ok = unsafe {
            K32GetProcessMemoryInfo(
                handle,
                &mut mem,
                std::mem::size_of::<ProcessMemoryCounters>() as u32,
            )
        };
        unsafe {
            CloseHandle(handle);
        }
        if ok != 0 && mem.working_set_size > 0 {
            Some(mem.working_set_size as u64)
        } else {
            None
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = pid;
        None
    }
}

fn is_openwrt_runtime() -> bool {
    std::env::var("KAZE_OPENWRT_MODE")
        .ok()
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

fn read_linux_mem_total_kb() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let txt = std::fs::read_to_string("/proc/meminfo").ok()?;
        for line in txt.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                return rest.split_whitespace().next()?.parse::<u64>().ok();
            }
        }
        None
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

fn openwrt_go_mem_limits(mem_total_kb: u64) -> (String, String) {
    let mem_mb = mem_total_kb / 1024;
    let limit_mb = (mem_mb / 4).clamp(64, 384);
    let gogc = if mem_mb <= 384 {
        "40"
    } else if mem_mb <= 1536 {
        "50"
    } else {
        "75"
    };
    (format!("{}MiB", limit_mb), gogc.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{AppConfig, Subscription};

    #[tokio::test]
    async fn single_delay_retries_only_once_and_never_selects_a_proxy() {
        use tokio::io::{AsyncReadExt,AsyncWriteExt};
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut cfg = AppConfig::default();
        cfg.settings.controller_port = server.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            for delay in [0,32,0,0] {
                let (mut stream,_) = server.accept().await.unwrap();
                let mut buffer = [0;2048];
                let n = stream.read(&mut buffer).await.unwrap();
                assert!(buffer[..n].starts_with(b"GET /proxies/Local/delay?"));
                let body = serde_json::json!({"delay":delay}).to_string();
                let response = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body);
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let mgr = MihomoManager::new();
        assert_eq!(mgr.test_proxy_delay(&cfg,"Local").await.unwrap(),Some(32));
        assert_eq!(mgr.test_proxy_delay(&cfg,"Local").await.unwrap(),None);
        task.await.unwrap();
        assert!(!mgr.check_after_resume(&Mutex::new(cfg.clone()), 1234).await.unwrap());
    }

    #[test]
    fn openwrt_go_mem_limits_scale_safely() {
        assert_eq!(openwrt_go_mem_limits(256 * 1024), ("64MiB".into(), "40".into()));
        assert_eq!(openwrt_go_mem_limits(512 * 1024), ("128MiB".into(), "50".into()));
        assert_eq!(openwrt_go_mem_limits(1024 * 1024), ("256MiB".into(), "50".into()));
        assert_eq!(openwrt_go_mem_limits(4096 * 1024), ("384MiB".into(), "75".into()));
    }

    #[test]
    fn connection_tracker_captures_closed_ring_buffer_and_enforces_cap() {
        let make_conn = |id: &str, start: &str| ConnectionItem {
            id: id.to_string(),
            host: format!("{}.example.com", id),
            dst_port: "443".into(),
            source_ip: "127.0.0.1".into(),
            network: "TCP".into(),
            conn_type: "Tun".into(),
            process: "chrome.exe".into(),
            process_path: r"C:\Program Files\Google\Chrome\Application\chrome.exe".into(),
            rule: "MATCH".into(),
            rule_payload: String::new(),
            chains: vec!["Proxy".into()],
            upload: 100,
            download: 200,
            start: start.to_string(),
            closed_at: None,
        };

        let mut tracker = ConnectionTracker::default();
        tracker.ingest(
            &[
                make_conn("c1", "2026-12-13T10:00:01Z"),
                make_conn("c2", "2026-12-13T10:00:02Z"),
                make_conn("c3", "2026-12-13T10:00:03Z"),
            ],
            1_000,
        );
        assert!(tracker.snapshot_closed().is_empty());

        // c1 and c3 disappear while window is hidden; c2 stays active
        tracker.ingest(&[make_conn("c2", "2026-12-13T10:00:02Z")], 2_000);
        let closed = tracker.snapshot_closed();
        assert_eq!(closed.len(), 2);
        assert_eq!(closed[0].id, "c3");
        assert_eq!(closed[0].closed_at, Some(2_000));
        assert_eq!(closed[1].id, "c1");
        assert_eq!(closed[1].closed_at, Some(2_000));

        // Flush remaining active connection on stop
        tracker.flush_active_as_closed(3_000);
        let closed_after_stop = tracker.snapshot_closed();
        assert_eq!(closed_after_stop.len(), 3);
        assert_eq!(closed_after_stop[0].id, "c2");
        assert_eq!(closed_after_stop[0].closed_at, Some(3_000));

        // Enforce strict ring buffer cap (MAX_CLOSED_CONNECTIONS = 300)
        let batch: Vec<ConnectionItem> = (0..320)
            .map(|i| make_conn(&format!("bulk-{:03}", i), &format!("2026-12-13T10:01:{:02}Z", i % 60)))
            .collect();
        tracker.ingest(&batch, 4_000);
        tracker.ingest(&[], 5_000);
        assert_eq!(tracker.snapshot_closed().len(), MAX_CLOSED_CONNECTIONS);
    }

    #[test]
    fn details_keep_timeout_and_use_the_configured_probe_series() {
        let raw = serde_json::json!({
            "history": [{"delay": 800}],
            "extra": {"url": {"history": [
                {"time": "2026-01-01T08:00:00+08:00", "delay": 42, "other": "private"},
                {"delay": 0}, {"delay": "invalid"}
            ]}}
        });
        assert_eq!(delay_history(&raw, "url"), vec![
            serde_json::json!({"at": 1767225600, "ms": 42}),
            serde_json::json!({"at": null, "ms": 0})
        ]);
    }

    #[tokio::test]
    async fn real_mihomo_process_lifecycle_and_api_work() {
        let tmp = std::env::temp_dir().join(format!("kaze-live-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(tmp.join("providers")).unwrap();

        let sample_provider = r#"proxies:
  - name: "Traffic: 10 GB"
    type: ss
    server: 127.0.0.1
    port: 10001
    cipher: aes-128-gcm
    password: pass
  - name: "HK-Edge-01"
    type: ss
    server: 127.0.0.1
    port: 10002
    cipher: aes-128-gcm
    password: pass
  - name: "US-Edge-01"
    type: ss
    server: 127.0.0.1
    port: 10003
    cipher: aes-128-gcm
    password: pass
"#;
        let p_src = tmp.join("providers").join("sub-live.yaml");
        std::fs::write(&p_src, sample_provider).unwrap();

        let mut cfg = AppConfig::default();
        cfg.settings.mixed_port = 19771;
        cfg.settings.controller_port = 19772;
        cfg.subscriptions.push(Subscription {
            id: "sub-live".into(),
            name: "测试主力".into(),
            kind: "file".into(),
            url: p_src.display().to_string(),
            role: "primary".into(),
            enabled: true,
            interval: 3600,
            prefix: String::new(),
            updated_at: None,
            traffic_info: None,
            update_proxy: None,
        });

        let yaml = config_gen::generate_mihomo_yaml(&cfg, &tmp).unwrap();
        let cfg_path = tmp.join("config.yaml");
        std::fs::write(&cfg_path, &yaml).unwrap();

        let bin = MihomoManager::find_binary().expect("mihomo binary not found");
        let child = Command::new(&bin)
            .arg("-d")
            .arg(&tmp)
            .arg("-f")
            .arg(&cfg_path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("spawn mihomo");

        let mgr = MihomoManager::new();
        *mgr.child.lock().await = Some(child);

        let mut version = None;
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_millis(120)).await;
            if let Ok(v) = mgr.fetch_version(&cfg).await {
                version = Some(v);
                break;
            }
        }
        let ver = version.expect("mihomo controller did not respond");
        assert!(
            !ver.is_empty() && ver != "unknown" && ver.chars().any(|c| c.is_ascii_digit()),
            "unexpected mihomo version: {}",
            ver
        );

        let overview = mgr.get_proxies(&cfg).await.expect("get_proxies failed");
        assert!(
            !overview.groups.iter().any(|g| g.name.contains("自动优选")),
            "hidden regional helper groups should stay hidden from top-level groups: {:?}",
            overview.groups.iter().map(|g| &g.name).collect::<Vec<_>>()
        );
        let ai_group = overview
            .groups
            .iter()
            .find(|g| g.name == "AI 服务")
            .expect("AI 服务 group missing");
        assert_eq!(
            ai_group.nodes.first().map(|n| n.name.as_str()),
            Some("AI 服务 · 自动优选"),
            "AI 服务 should default to regional helper before unfiltered Auto"
        );
        assert_eq!(
            ai_group.resolved_now.as_deref(),
            Some("US-Edge-01"),
            "AI 服务 should resolve through hidden regional helper directly to US node"
        );
        let primary_group = overview
            .groups
            .iter()
            .find(|g| g.name == "Auto 自动测速")
            .expect("Auto 自动测速 group missing");
        let node_names: Vec<&str> = primary_group.nodes.iter().map(|n| n.name.as_str()).collect();
        assert!(node_names.contains(&"HK-Edge-01"), "real node missing: {:?}", node_names);
        assert!(
            !node_names.iter().any(|n| n.contains("Traffic")),
            "info dummy node was not filtered: {:?}",
            node_names
        );

        let conns = mgr.get_connections(&cfg).await.expect("get_connections failed");
        assert!(conns.connections.is_empty());

        // Verify graceful TUN disable PATCH endpoint accepted by real Mihomo core
        let patch_resp = mgr
            .http
            .patch(format!("{}/configs", MihomoManager::base_url(&cfg)))
            .header("Authorization", MihomoManager::auth_header(&cfg))
            .json(&serde_json::json!({ "tun": { "enable": false } }))
            .send()
            .await
            .expect("PATCH /configs tun disable failed");
        assert!(
            patch_resp.status().is_success(),
            "PATCH /configs tun disable returned {}",
            patch_resp.status()
        );

        mgr.patch_mode(&cfg, "direct").await.expect("patch_mode failed");
        mgr.stop().await.expect("stop failed");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn port_conflict_helpers_parse_owner_and_format_message() {
        let sample = "\
  TCP    0.0.0.0:7897           0.0.0.0:0              LISTENING       4321
  TCP    127.0.0.1:19097        0.0.0.0:0              LISTENING       9999
  TCP    127.0.0.1:7897         127.0.0.1:51234        ESTABLISHED     8888
";
        assert_eq!(parse_netstat_listener_pid(sample, 7897, Some(9999)), Some(4321));
        assert_eq!(parse_netstat_listener_pid(sample, 7897, Some(4321)), None);
        assert_eq!(parse_netstat_listener_pid(sample, 19198, None), None);

        let c = build_port_conflict(7897, 0, Some((4321, Some("verge-mihomo.exe".to_string()))));
        assert_eq!(c.expected_port, 7897);
        assert_eq!(c.actual_port, 0);
        assert!(c.message.contains("verge-mihomo.exe"));
        assert!(c.message.contains("4321"));

        let c_unknown = build_port_conflict(7897, 0, None);
        assert!(c_unknown.message.contains("7897"));
        assert!(c_unknown.message.contains("更换代理端口"));
    }
}

pub(crate) fn build_port_conflict(
    expected_port: u16,
    actual_port: u16,
    owner: Option<(u32, Option<String>)>,
) -> PortConflictInfo {
    let (owner_pid, owner_name) = match owner {
        Some((pid, name)) => (Some(pid), name),
        None => (None, None),
    };
    let message = match (&owner_name, owner_pid) {
        (Some(name), Some(pid)) => format!(
            "混合代理端口 {} 未成功监听（当前实际端口: {}），疑似被进程 {} (PID {}) 占用。请关闭冲突进程或在设置中更换代理端口。",
            expected_port, actual_port, name, pid
        ),
        (None, Some(pid)) => format!(
            "混合代理端口 {} 未成功监听（当前实际端口: {}），疑似被 PID {} 占用。请关闭冲突进程或在设置中更换代理端口。",
            expected_port, actual_port, pid
        ),
        _ => format!(
            "混合代理端口 {} 未成功监听（当前实际端口: {}），可能与其他本地代理或系统保留端口冲突。请在设置中更换代理端口后重试。",
            expected_port, actual_port
        ),
    };
    PortConflictInfo {
        expected_port,
        actual_port,
        owner_pid,
        owner_name,
        message,
    }
}

#[cfg(any(windows, test))]
pub(crate) fn parse_netstat_listener_pid(
    output: &str,
    port: u16,
    exclude_pid: Option<u32>,
) -> Option<u32> {
    let suffix = format!(":{}", port);
    for line in output.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 5 {
            continue;
        }
        if !cols[0].eq_ignore_ascii_case("TCP") {
            continue;
        }
        if !cols[1].ends_with(&suffix) {
            continue;
        }
        // Locale-independent check: on every Windows locale, TCP LISTENING rows have remote
        // endpoint `0.0.0.0:0` or `[::]:0`, avoiding localized state string mismatches.
        let is_listening = cols[3].eq_ignore_ascii_case("LISTENING")
            || cols[2] == "0.0.0.0:0"
            || cols[2] == "[::]:0";
        if !is_listening {
            continue;
        }
        if let Ok(pid) = cols[4].parse::<u32>() {
            if pid > 0 && Some(pid) != exclude_pid {
                return Some(pid);
            }
        }
    }
    None
}

#[cfg(windows)]
fn query_windows_process_name(pid: u32) -> Option<String> {
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> isize;
        fn QueryFullProcessImageNameW(
            h_process: isize,
            dw_flags: u32,
            lp_exe_name: *mut u16,
            lpdw_size: *mut u32,
        ) -> i32;
        fn CloseHandle(h_object: isize) -> i32;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h == 0 || h == -1 {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
        let _ = CloseHandle(h);
        if ok == 0 || len == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        std::path::Path::new(&full)
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
}

#[cfg(windows)]
fn detect_tcp_port_owner(port: u16, exclude_pid: Option<u32>) -> Option<(u32, Option<String>)> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    for proto in ["tcp", "tcpv6"] {
        let Ok(out) = std::process::Command::new("netstat")
            .args(["-ano", "-p", proto])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        else {
            continue;
        };
        let text = String::from_utf8_lossy(&out.stdout);
        if let Some(pid) = parse_netstat_listener_pid(&text, port, exclude_pid) {
            let name = query_windows_process_name(pid);
            return Some((pid, name));
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn detect_tcp_port_owner(port: u16, exclude_pid: Option<u32>) -> Option<(u32, Option<String>)> {
    let mut inodes = std::collections::HashSet::new();
    for path in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let Ok(content) = std::fs::read_to_string(path) else {
            continue;
        };
        for line in content.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 10 || cols[3] != "0A" {
                continue;
            }
            let Some((_, port_hex)) = cols[1].rsplit_once(':') else {
                continue;
            };
            if u16::from_str_radix(port_hex, 16).ok() == Some(port) && cols[9] != "0" {
                inodes.insert(format!("socket:[{}]", cols[9]));
            }
        }
    }
    if inodes.is_empty() {
        return None;
    }
    let Ok(proc_dir) = std::fs::read_dir("/proc") else {
        return None;
    };
    for entry in proc_dir.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        if pid == 0 || Some(pid) == exclude_pid {
            continue;
        }
        let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            if let Ok(target) = std::fs::read_link(fd.path()) {
                if inodes.contains(target.to_string_lossy().as_ref()) {
                    let name = std::fs::read_to_string(entry.path().join("comm"))
                        .ok()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    return Some((pid, name));
                }
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn detect_tcp_port_owner(port: u16, exclude_pid: Option<u32>) -> Option<(u32, Option<String>)> {
    let out = std::process::Command::new("lsof")
        .args(["-nP", &format!("-iTCP:{}", port), "-sTCP:LISTEN", "-F", "pc"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut cur_pid: Option<u32> = None;
    let mut cur_name: Option<String> = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix('p') {
            if let Some(pid) = cur_pid.filter(|&p| p > 0 && Some(p) != exclude_pid) {
                return Some((pid, cur_name));
            }
            cur_pid = rest.trim().parse::<u32>().ok();
            cur_name = None;
        } else if let Some(rest) = line.strip_prefix('c') {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                cur_name = Some(trimmed.to_string());
            }
        }
    }
    cur_pid
        .filter(|&p| p > 0 && Some(p) != exclude_pid)
        .map(|pid| (pid, cur_name))
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn detect_tcp_port_owner(_port: u16, _exclude_pid: Option<u32>) -> Option<(u32, Option<String>)> {
    None
}

