use crate::mihomo::MihomoManager;
use crate::traffic_stats::TrafficStatsSnapshot;
use crate::models::{
    AppConfig, AppSettings, AppStateSnapshot, AppUpdateInfo, BackupExportResult,
    BackupInspectResult, BackupScopes, ConnectionsSnapshot, CoreUpdateInfo, CustomNode,
    CustomProxyGroup, CustomRule, DevicePolicy, DownloadedUpdateResult, GlobalOverrideConfig,
    GlobalOverrideValidationResult, LeakTestResult, LogEntry, NodeExitProbeResult,
    ParsedNodePreview,
    ProxiesOverview, RouteTestRequest, RouteTestResult, RuleProviderItem, Subscription,
    SubscriptionInspection, SubscriptionYamlPayload, TrafficSnapshot, TunPermissionInfo,
    WebDavSyncConfig, WebDavSyncResult, WebDavTestResult,
};
#[cfg(feature = "desktop-tools")]
use crate::models::{RuleSetEntriesPage, RuleSetGlobalMatch, SystemAppProcess};
use crate::{
    ai_guide, config_gen, diagnostics, models, node_uri, override_yaml, store, sub_fetch, sync,
    updater,
};
#[cfg(feature = "desktop-tools")]
use crate::{mrs, sysproc};
use chrono::Local;
use std::collections::HashMap;
use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use tokio::sync::Mutex;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum ServiceError {
    BadRequest(String),
    NotFound(String),
    BadGateway(String),
    Internal(String),
}

impl ServiceError {
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self::BadRequest(msg.into())
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self::NotFound(msg.into())
    }

    pub fn bad_gateway(msg: impl Into<String>) -> Self {
        Self::BadGateway(msg.into())
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self::Internal(msg.into())
    }
}

impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest(m)
            | Self::NotFound(m)
            | Self::BadGateway(m)
            | Self::Internal(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for ServiceError {}

pub type ServiceResult<T> = Result<T, ServiceError>;

pub struct SettingsApplyOutcome {
    pub prev_cfg: AppConfig,
    pub old: AppSettings,
    pub new_cfg: AppConfig,
    pub running: bool,
    pub needs_restart: bool,
    pub core_config_changed: bool,
}

#[derive(Clone)]
pub struct AppService {
    pub config: Arc<Mutex<AppConfig>>,
    pub core: Arc<MihomoManager>,
    sub_mutation_lock: Arc<Mutex<()>>,
    refresh_backoff: Arc<Mutex<HashMap<String, std::time::Instant>>>,
}

impl AppService {
    pub fn new(config: Arc<Mutex<AppConfig>>, core: Arc<MihomoManager>) -> Self {
        Self {
            config,
            core,
            sub_mutation_lock: Arc::new(Mutex::new(())),
            refresh_backoff: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub async fn config_clone(&self) -> AppConfig {
        self.config.lock().await.clone()
    }

    pub async fn snapshot(&self, tun_perm: TunPermissionInfo) -> AppStateSnapshot {
        let cfg = self.config.lock().await.clone();
        let core = self.core.status(&cfg, tun_perm).await;
        AppStateSnapshot { config: cfg, core }
    }

    pub async fn rollback_config(&self, prev_cfg: AppConfig) {
        {
            let mut guard = self.config.lock().await;
            *guard = prev_cfg.clone();
            let _ = store::save_config(&guard);
        }
        let _ = config_gen::write_mihomo_config(&prev_cfg);
    }

    pub async fn clear_cache_core(&self) -> ServiceResult<AppConfig> {
        let cfg = self.config.lock().await.clone();
        let _ = self.core.close_all_connections(&cfg).await;
        self.core
            .stop()
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))?;
        store::clear_runtime_cache().map_err(|e| ServiceError::internal(e.to_string()))?;
        #[cfg(feature = "desktop-tools")]
        mrs::invalidate_all_cache();
        self.core
            .push_log("info", "已清除 Fake-IP 与规则缓存，正在重建内核会话")
            .await;
        self.core
            .start(&cfg)
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))?;
        Ok(cfg)
    }

    pub async fn set_mode(&self, mode: &str) -> ServiceResult<AppConfig> {
        let normalized = match mode {
            "global" => "global",
            "direct" => "direct",
            _ => "rule",
        }
        .to_string();

        let cfg = {
            let mut guard = self.config.lock().await;
            guard.settings.mode = normalized.clone();
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            guard.clone()
        };

        let _ = config_gen::write_mihomo_config(&cfg);
        self.core
            .patch_mode(&cfg, &normalized)
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))?;
        if cfg.settings.auto_close_connections {
            let _ = self.core.close_all_connections(&cfg).await;
        }
        Ok(cfg)
    }

    pub async fn update_settings_core(
        &self,
        mut settings: AppSettings,
    ) -> ServiceResult<SettingsApplyOutcome> {
        if settings.mixed_port < 1024 || settings.controller_port < 1024 {
            return Err(ServiceError::bad_request(
                "代理端口与控制端口必须在 1024–65535 之间",
            ));
        }
        if settings.mixed_port == settings.controller_port {
            return Err(ServiceError::bad_request(
                "混合代理端口不能与 Mihomo 外部控制端口重复",
            ));
        }
        if !config_gen::is_openwrt_mode() {
            if settings.local_api_port < 1024 {
                return Err(ServiceError::bad_request(
                    "本地控制 API 端口必须在 1024–65535 之间",
                ));
            }
            if settings.local_api_port == settings.mixed_port
                || settings.local_api_port == settings.controller_port
            {
                return Err(ServiceError::bad_request(
                    "本地控制 API 端口不能与混合代理端口或 Mihomo 控制端口重复",
                ));
            }
        }
        let sanitize_keywords = |items: Vec<String>| -> Vec<String> {
            let mut seen = std::collections::HashSet::new();
            let mut out = Vec::new();
            for raw in items {
                let clean: String = raw
                    .chars()
                    .filter(|c| !matches!(c, '\r' | '\n' | '\0'))
                    .collect();
                let trimmed = clean.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if seen.insert(trimmed.to_lowercase()) {
                    out.push(trimmed.to_string());
                }
            }
            out
        };
        settings.extra_exclude_keywords = sanitize_keywords(settings.extra_exclude_keywords);
        settings.keep_node_keywords = sanitize_keywords(settings.keep_node_keywords);

        let (prev_cfg, old, new_cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            let old = guard.settings.clone();
            if settings.controller_secret.trim().is_empty()
                || settings.controller_secret.trim() == "********"
            {
                settings.controller_secret = old.controller_secret.clone();
            }
            if settings.local_api_token.trim().is_empty()
                || settings.local_api_token.trim() == "********"
            {
                settings.local_api_token = if old.local_api_token.trim().is_empty() {
                    models::generate_local_api_token()
                } else {
                    old.local_api_token.clone()
                };
            }
            if !settings.use_client_rules && settings.active_single_sub_id.is_none() {
                settings.active_single_sub_id = guard
                    .subscriptions
                    .iter()
                    .find(|s| s.enabled)
                    .or_else(|| guard.subscriptions.first())
                    .map(|s| s.id.clone());
            }
            if settings.use_client_rules
                && !guard.subscriptions.is_empty()
                && guard.proxy_groups.is_empty()
            {
                guard.proxy_groups = models::default_proxy_groups();
            }
            if settings.update_check_interval_mins == 0 {
                settings.update_check_interval_mins = 60;
            } else {
                settings.update_check_interval_mins =
                    settings.update_check_interval_mins.clamp(15, 1440);
            }
            if settings.url_test_interval == 0 {
                settings.url_test_interval = 3600;
            } else {
                settings.url_test_interval = settings.url_test_interval.clamp(30, 86400);
            }
            guard.settings = settings;
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, old, guard.clone())
        };

        let needs_restart = old.mixed_port != new_cfg.settings.mixed_port
            || old.controller_port != new_cfg.settings.controller_port
            || old.controller_secret != new_cfg.settings.controller_secret
            || old.enable_tun != new_cfg.settings.enable_tun
            || old.tun_stack != new_cfg.settings.tun_stack
            || old.tun_strict_route != new_cfg.settings.tun_strict_route
            || old.dns_fake_ip != new_cfg.settings.dns_fake_ip
            || config_gen::probe_port(&prev_cfg) != config_gen::probe_port(&new_cfg);

        let core_config_changed = needs_restart
            || old.mode != new_cfg.settings.mode
            || old.allow_lan != new_cfg.settings.allow_lan
            || old.ipv6 != new_cfg.settings.ipv6
            || old.test_url != new_cfg.settings.test_url
            || old.url_test_interval != new_cfg.settings.url_test_interval
            || old.avoid_high_rate_in_auto != new_cfg.settings.avoid_high_rate_in_auto
            || old.resolve_cn_ip_for_direct != new_cfg.settings.resolve_cn_ip_for_direct
            || old.extra_exclude_keywords != new_cfg.settings.extra_exclude_keywords
            || old.keep_node_keywords != new_cfg.settings.keep_node_keywords
            || old.use_client_rules != new_cfg.settings.use_client_rules
            || old.active_single_sub_id != new_cfg.settings.active_single_sub_id
            || old.log_level != new_cfg.settings.log_level
            || old.enable_sniffer != new_cfg.settings.enable_sniffer
            || old.tcp_concurrent != new_cfg.settings.tcp_concurrent
            || old.unified_delay != new_cfg.settings.unified_delay
            || old.fake_ip_filter_extra != new_cfg.settings.fake_ip_filter_extra;

        let route_policy_changed = old.use_client_rules != new_cfg.settings.use_client_rules
            || old.active_single_sub_id != new_cfg.settings.active_single_sub_id
            || old.mode != new_cfg.settings.mode;

        let (running, _) = self.core.is_running().await;
        if core_config_changed {
            if running {
                if needs_restart {
                    if let Err(e) = self.core.restart(&new_cfg).await {
                        self.rollback_config(prev_cfg.clone()).await;
                        let _ = self.core.start(&prev_cfg).await;
                        return Err(ServiceError::internal(format!(
                            "应用设置失败，已自动回滚: {}",
                            e
                        )));
                    }
                } else if let Err(e) = self.core.reload_config(&new_cfg).await {
                    self.rollback_config(prev_cfg).await;
                    return Err(ServiceError::internal(e.to_string()));
                } else if route_policy_changed && new_cfg.settings.auto_close_connections {
                    let _ = self.core.close_all_connections(&new_cfg).await;
                }
            } else {
                let _ = config_gen::write_mihomo_config(&new_cfg);
            }
        }

        Ok(SettingsApplyOutcome {
            prev_cfg,
            old,
            new_cfg,
            running,
            needs_restart,
            core_config_changed,
        })
    }

    // ---------- Subscriptions ----------

    fn normalize_update_proxy(raw: Option<String>) -> ServiceResult<Option<String>> {
        let Some(val) = raw else {
            return Ok(None);
        };
        if val.contains('\n') || val.contains('\r') {
            return Err(ServiceError::bad_request("更新代理名称不能包含换行符"));
        }
        let trimmed = val.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        if trimmed.eq_ignore_ascii_case("DIRECT") {
            return Ok(Some("DIRECT".to_string()));
        }
        Ok(Some(trimmed.to_string()))
    }

    async fn fetch_subscription_with_proxy(
        &self,
        cfg: &AppConfig,
        url: &str,
        update_proxy: Option<&str>,
        sub_label: &str,
    ) -> ServiceResult<(sub_fetch::RemoteSubscriptionMeta, Option<String>)> {
        let target = update_proxy.map(str::trim).filter(|s| !s.is_empty());

        let Some(target) = target else {
            let (running, _) = self.core.is_running().await;
            let proxy_port = if running {
                Some(cfg.settings.mixed_port)
            } else {
                None
            };
            let meta = sub_fetch::fetch_remote_subscription_meta(url, proxy_port).await;
            return Ok((meta, None));
        };

        if target.eq_ignore_ascii_case("DIRECT") {
            let meta = sub_fetch::fetch_remote_subscription_via_port(url, None, 5, 12).await;
            if let Some(m) = meta.filter(|m| m.body.is_some()) {
                self.core
                    .push_log("info", format!("订阅「{}」通过直连拉取成功", sub_label))
                    .await;
                return Ok((m, Some("DIRECT".to_string())));
            }
            return Err(ServiceError::bad_gateway(format!(
                "通过直连拉取订阅「{}」失败，请检查链接或改用代理更新",
                sub_label
            )));
        }

        let (running, _) = self.core.is_running().await;
        if !running {
            return Err(ServiceError::bad_request(format!(
                "核心未运行，无法通过代理「{}」更新订阅，请先启动核心或切换为自动/直连",
                target
            )));
        }

        let overview = self
            .core
            .get_proxies(cfg)
            .await
            .map_err(|e| ServiceError::internal(format!("获取当前代理列表失败: {}", e)))?;
        let mut candidates = sub_fetch::resolve_subscription_proxy_candidates(&overview, target)
            .map_err(ServiceError::bad_request)?;
        const MAX_POLL_CANDIDATES: usize = 24;
        const MAX_POLL_TOTAL_SECS: u64 = 60;
        let full_count = candidates.len();
        if candidates.len() > MAX_POLL_CANDIDATES {
            candidates.truncate(MAX_POLL_CANDIDATES);
        }
        let total = candidates.len();

        let probe_port = config_gen::probe_port(cfg);
        let (connect_secs, total_secs) = if total > 1 { (3, 8) } else { (5, 12) };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(MAX_POLL_TOTAL_SECS);

        let mut tried = 0usize;
        let mut select_errors = 0usize;
        let mut timed_out_budget = false;

        for (idx, node_name) in candidates.iter().enumerate() {
            if idx > 0 && std::time::Instant::now() >= deadline {
                timed_out_budget = true;
                break;
            }
            // Acquire probe_lock per attempt so interactive single-node probes are never starved
            let attempt_res = {
                let _probe_guard = self.core.acquire_probe_lock().await;
                if let Err(e) = self.core.select_probe_node(cfg, node_name).await {
                    select_errors += 1;
                    if select_errors == 1 {
                        self.core
                            .push_log(
                                "warning",
                                format!(
                                    "订阅「{}」切换探测通道到节点「{}」失败: {}",
                                    sub_label, node_name, e
                                ),
                            )
                            .await;
                    }
                    continue;
                }
                tried += 1;
                sub_fetch::fetch_remote_subscription_via_port(
                    url,
                    Some(probe_port),
                    connect_secs,
                    total_secs,
                )
                .await
            };
            if let Some(meta) = attempt_res {
                if meta.body.is_some() {
                    if full_count > 1 {
                        self.core
                            .push_log(
                                "info",
                                format!(
                                    "订阅「{}」通过代理组「{}」轮询更新成功（第 {}/{} 个节点：{}）",
                                    sub_label,
                                    target,
                                    idx + 1,
                                    total,
                                    node_name
                                ),
                            )
                            .await;
                    } else {
                        self.core
                            .push_log(
                                "info",
                                format!(
                                    "订阅「{}」通过指定节点「{}」更新成功",
                                    sub_label, node_name
                                ),
                            )
                            .await;
                    }
                    return Ok((meta, Some(node_name.clone())));
                }
            }
        }

        if tried == 0 && select_errors > 0 {
            return Err(ServiceError::bad_gateway(format!(
                "通过「{}」拉取订阅「{}」失败：未能将内部探测通道切换到可用节点，请重载配置或重启核心后重试",
                target, sub_label
            )));
        }

        if full_count > 1 {
            let reason = if timed_out_budget {
                format!("（已达 {}s 轮询超时上限）", MAX_POLL_TOTAL_SECS)
            } else {
                String::new()
            };
            Err(ServiceError::bad_gateway(format!(
                "已通过代理组「{}」依次轮询 {} 个优先节点拉取订阅「{}」{}，均未成功，请更换代理组/节点或检查订阅链接",
                target, tried.max(1), sub_label, reason
            )))
        } else {
            Err(ServiceError::bad_gateway(format!(
                "通过指定节点「{}」拉取订阅「{}」失败，请更换节点或检查订阅链接",
                target, sub_label
            )))
        }
    }

    pub async fn import_url_subscription(
        &self,
        url: &str,
        name: Option<String>,
        update_proxy: Option<String>,
    ) -> ServiceResult<()> {
        let trimmed = url.trim().to_string();
        if trimmed.is_empty()
            || (!trimmed.starts_with("http://") && !trimmed.starts_with("https://"))
        {
            return Err(ServiceError::bad_request(
                "请输入有效的 http:// 或 https:// 订阅链接",
            ));
        }

        let normalized_proxy = Self::normalize_update_proxy(update_proxy)?;
        let cfg_snapshot = self.config.lock().await.clone();
        let label = name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("新订阅");

        let (meta, _used_node) = self
            .fetch_subscription_with_proxy(
                &cfg_snapshot,
                &trimmed,
                normalized_proxy.as_deref(),
                label,
            )
            .await?;

        let derived_name = name
            .filter(|n| !n.trim().is_empty())
            .or(meta.name)
            .unwrap_or_else(|| {
                url::Url::parse(&trimmed).ok()
                    .and_then(|url| url.host_str().map(str::to_string))
                    .unwrap_or_else(|| "新订阅".to_string())
            });

        let sub_id = format!("sub-{}", &Uuid::new_v4().to_string()[..8]);
        let content = meta.body.ok_or_else(|| ServiceError::bad_gateway(
            "未获取到有效的订阅内容，请检查链接或更新通道".to_string()
        ))?;
        let sub = Subscription {
            id: sub_id.clone(),
            name: derived_name,
            kind: "http".to_string(),
            url: trimmed,
            role: "primary".to_string(),
            enabled: true,
            interval: 86400,
            prefix: String::new(),
            updated_at: Some(Local::now().format("%Y-%m-%d %H:%M").to_string()),
            traffic_info: meta.traffic_info,
            update_proxy: normalized_proxy,
        };

        self.apply_subscription(sub, Some(content), true).await
    }

    pub async fn save_subscription(
        &self,
        mut sub: Subscription,
        allow_local_host_copy: bool,
    ) -> ServiceResult<()> {
        if sub.name.trim().is_empty() || sub.url.trim().is_empty() {
            return Err(ServiceError::bad_request("订阅名称和地址不能为空"));
        }
        if sub.id.trim().is_empty() {
            sub.id = format!("sub-{}", &Uuid::new_v4().to_string()[..8]);
        }
        store::validate_sub_id(&sub.id).map_err(|e| ServiceError::bad_request(e.to_string()))?;
        let cached = store::provider_file_path(&sub.id).is_file();
        let content = if sub.kind == "file" {
            sub.update_proxy = None;
            if !allow_local_host_copy {
                sub.url = updater::sanitize_filename(sub.url.trim());
            }
            if allow_local_host_copy && Path::new(sub.url.trim()).is_file() {
                Some(std::fs::read_to_string(sub.url.trim())
                    .map_err(|e| ServiceError::bad_request(e.to_string()))?)
            } else if cached {
                None
            } else {
                return Err(ServiceError::bad_request("请先选择并上传本地订阅文件"));
            }
        } else {
            if !sub.url.trim().starts_with("http://") && !sub.url.trim().starts_with("https://") {
                return Err(ServiceError::bad_request("远程订阅地址必须以 http:// 或 https:// 开头"));
            }
            sub.kind = "http".into();
            sub.url = sub.url.trim().to_string();
            sub.update_proxy = Self::normalize_update_proxy(sub.update_proxy)?;
            let cfg = self.config_clone().await;
            if cfg.subscriptions.iter().any(|s| {
                s.id == sub.id && s.url.trim() == sub.url.trim() && s.kind == sub.kind
            }) {
                None
            } else {
                let (meta, _) = self.fetch_subscription_with_proxy(
                    &cfg, &sub.url, sub.update_proxy.as_deref(), &sub.name,
                ).await?;
                sub.traffic_info = meta.traffic_info;
                Some(meta.body.ok_or_else(|| ServiceError::bad_gateway("未获取到有效的订阅内容"))?)
            }
        };
        sub.updated_at = Some(Local::now().format("%Y-%m-%d %H:%M").to_string());
        self.apply_subscription(sub, content, false).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn save_uploaded_subscription(
        &self,
        id: String,
        name: String,
        filename: String,
        content: String,
        role: String,
        prefix: String,
        enable_now: bool,
    ) -> ServiceResult<()> {
        if name.trim().is_empty() {
            return Err(ServiceError::bad_request("配置显示名称不能为空"));
        }
        let sub_id = if id.trim().is_empty() {
            format!("sub-{}", &Uuid::new_v4().to_string()[..8])
        } else {
            id
        };
        store::validate_sub_id(&sub_id).map_err(|e| ServiceError::bad_request(e.to_string()))?;
        let sub = Subscription {
            id: sub_id.clone(),
            name: name.trim().to_string(),
            kind: "file".to_string(),
            url: if filename.trim().is_empty() {
                format!("{}.yaml", sub_id)
            } else {
                updater::sanitize_filename(filename.trim())
            },
            role: if role == "backup" { "backup" } else { "primary" }.into(),
            enabled: enable_now,
            interval: 86400,
            prefix,
            updated_at: Some(Local::now().format("%Y-%m-%d %H:%M").to_string()),
            traffic_info: sub_fetch::extract_traffic_info_from_yaml(&content),
            update_proxy: None,
        };
        self.apply_subscription(sub, Some(content), enable_now).await
    }

    async fn apply_subscription(
        &self,
        sub: Subscription,
        content: Option<String>,
        activate: bool,
    ) -> ServiceResult<()> {
        let _sub_lock = self.sub_mutation_lock.lock().await;
        let current = self.config_clone().await;
        let mut next = current.clone();
        let mut files = Vec::new();
        if let Some(raw) = content {
            sub_fetch::validate_provider(&raw, !next.settings.use_client_rules)
                .await
                .map_err(ServiceError::bad_request)?;
            files.push((sub.id.clone(), raw));
        }
        if activate && !next.settings.use_client_rules {
            next.settings.active_single_sub_id = Some(sub.id.clone());
        }
        if let Some(existing) = next.subscriptions.iter_mut().find(|s| s.id == sub.id) {
            *existing = sub;
        } else {
            next.subscriptions.push(sub);
        }
        if next.settings.use_client_rules
            && next.proxy_groups.is_empty()
            && next.subscriptions.iter().any(|s| s.enabled)
        {
            next.proxy_groups = models::default_proxy_groups();
        }
        self.commit_subscriptions_unlocked(&current, next, files, true)
            .await?;
        Ok(())
    }

    // Serialize subscription commits via `sub_mutation_lock` WITHOUT holding `self.config`
    // across `mihomo -t`, core reload, or proxy verification HTTP requests.
    async fn commit_subscriptions_unlocked(
        &self,
        current: &AppConfig,
        mut next: AppConfig,
        files: Vec<(String, String)>,
        verify_loaded: bool,
    ) -> ServiceResult<AppConfig> {
        let mut previous = Vec::new();
        for (id, raw) in &files {
            let old = match std::fs::read_to_string(store::provider_file_path(id)) {
                Ok(raw) => Some(raw),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(ServiceError::internal(e.to_string())),
            };
            next.subscription_changes
                .insert(id.clone(), sub_fetch::changes(old.as_deref().unwrap_or(""), raw));
            previous.push((id.clone(), old));
        }
        for (written, (id, raw)) in files.iter().enumerate() {
            if let Err(e) = store::write_uploaded_provider_content(id, raw) {
                restore_provider_files(&previous[..written]).map_err(|err| {
                    ServiceError::internal(format!("写入失败：{e}。恢复订阅缓存失败：{err}"))
                })?;
                return Err(ServiceError::internal(e.to_string()));
            }
        }
        // Only require immediate inline-node verification for subscriptions that carry inline proxies;
        // external-provider-only configs download nodes asynchronously after reload.
        let expect_inline_ids: std::collections::HashSet<String> = files
            .iter()
            .filter(|(_, raw)| sub_fetch::count_yaml_proxies(raw) > 0)
            .map(|(id, _)| id.clone())
            .collect();
        let newly_enabled_ids: std::collections::HashSet<String> = next
            .subscriptions
            .iter()
            .filter(|s| {
                s.enabled
                    && !current
                        .subscriptions
                        .iter()
                        .any(|prev| prev.id == s.id && prev.enabled)
                    && sub_fetch::count_yaml_proxies(&store::read_provider_content(&s.id)) > 0
            })
            .map(|s| s.id.clone())
            .collect();

        let result: anyhow::Result<()> = async {
            self.core.reload_config(&next).await?;
            let active = if next.settings.use_client_rules {
                next.subscriptions.iter().any(|s| s.enabled)
            } else {
                !next.subscriptions.is_empty()
            };
            let should_verify_single = !next.settings.use_client_rules
                && next
                    .active_single_subscription()
                    .is_some_and(|s| {
                        sub_fetch::count_yaml_proxies(&store::read_provider_content(&s.id)) > 0
                    });
            let must_check_ids: Vec<String> = if next.settings.use_client_rules {
                next.subscriptions
                    .iter()
                    .filter(|s| {
                        s.enabled
                            && (expect_inline_ids.contains(&s.id)
                                || newly_enabled_ids.contains(&s.id))
                    })
                    .map(|s| s.id.clone())
                    .collect()
            } else {
                Vec::new()
            };

            if verify_loaded
                && active
                && self.core.is_running().await.0
                && (!must_check_ids.is_empty() || should_verify_single)
            {
                for attempt in 0..5 {
                    let pool = self.core.get_proxies(&next).await?;
                    let loaded = |id: &str| {
                        pool.providers.get(id).copied().unwrap_or(0) > 0
                            || pool
                                .all_nodes
                                .iter()
                                .any(|n| n.subscription_id.as_deref() == Some(id))
                    };
                    let ok = if next.settings.use_client_rules {
                        must_check_ids.iter().all(|id| loaded(id))
                    } else {
                        pool.all_nodes
                            .iter()
                            .any(|n| n.subscription_id.as_deref() != Some("__custom__"))
                    };
                    if ok {
                        break;
                    }
                    if attempt == 4 {
                        anyhow::bail!("内核未加载到订阅物理节点，拒绝空节点池");
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                }
            }
            store::save_config(&next)
        }
        .await;
        if let Err(e) = result {
            let restored = restore_provider_files(&previous);
            if let Err(rollback) = self.core.reload_config(current).await {
                return Err(ServiceError::internal(format!(
                    "更新失败：{e}。恢复旧配置失败：{rollback}"
                )));
            }
            restored.map_err(|err| {
                ServiceError::internal(format!("更新失败：{e}。恢复订阅缓存失败：{err}"))
            })?;
            return Err(ServiceError::internal(format!("更新失败，已恢复原配置：{e}")));
        }
        {
            let mut guard = self.config.lock().await;
            *guard = next.clone();
        }
        Ok(next)
    }

    pub async fn get_subscription_yaml(&self, id: &str) -> ServiceResult<SubscriptionYamlPayload> {
        store::validate_sub_id(id).map_err(|e| ServiceError::bad_request(e.to_string()))?;
        let sub = {
            let guard = self.config.lock().await;
            guard
                .subscriptions
                .iter()
                .find(|s| s.id == id)
                .cloned()
                .ok_or_else(|| ServiceError::not_found("未找到该订阅"))?
        };
        let path = store::provider_file_path(id);
        let content = store::read_provider_content(id);
        let size_bytes = content.len();
        Ok(SubscriptionYamlPayload {
            subscription: sub,
            file_path: path.display().to_string(),
            content,
            size_bytes,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn save_subscription_yaml(
        &self,
        id: &str,
        name: &str,
        url: &str,
        interval: u64,
        yaml_content: &str,
        update_proxy: Option<Option<String>>,
        allow_local_host_copy: bool,
    ) -> ServiceResult<()> {
        store::validate_sub_id(id).map_err(|e| ServiceError::bad_request(e.to_string()))?;
        if name.trim().is_empty() {
            return Err(ServiceError::bad_request("订阅名称不能为空"));
        }
        let next_update_proxy = match update_proxy {
            Some(inner) => Some(Self::normalize_update_proxy(inner)?),
            None => None,
        };
        let wrote_yaml = !yaml_content.trim().is_empty();
        let cfg = {
            let _sub_lock = self.sub_mutation_lock.lock().await;
            let current = self.config_clone().await;
            let mut next = current.clone();
            if wrote_yaml {
                sub_fetch::validate_provider(yaml_content, !next.settings.use_client_rules)
                    .await
                    .map_err(ServiceError::bad_request)?;
            }
            let Some(sub) = next.subscriptions.iter_mut().find(|s| s.id == id) else {
                return Err(ServiceError::not_found("未找到对应的订阅记录"));
            };

            let next_url = if sub.kind == "http" && !url.trim().is_empty() {
                url.trim().to_string()
            } else {
                sub.url.clone()
            };
            if sub.kind == "http"
                && !next_url.starts_with("http://")
                && !next_url.starts_with("https://")
            {
                return Err(ServiceError::bad_request(
                    "远程订阅地址必须以 http:// 或 https:// 开头",
                ));
            }
            if sub.kind == "file" && !allow_local_host_copy {
                sub.url = updater::sanitize_filename(sub.url.trim());
                if !wrote_yaml && !store::provider_file_path(id).is_file() {
                    return Err(ServiceError::bad_request(
                        "请通过「上传本地配置」接口上传 YAML 内容",
                    ));
                }
            }

            if wrote_yaml {
                if let Some(parsed_info) = sub_fetch::extract_traffic_info_from_yaml(yaml_content) {
                    sub.traffic_info = Some(parsed_info);
                }
            }
            sub.name = name.trim().to_string();
            if sub.kind == "http" {
                sub.url = next_url;
                if let Some(up) = next_update_proxy {
                    sub.update_proxy = up;
                }
            }
            sub.interval = interval;
            sub.updated_at = Some(Local::now().format("%Y-%m-%d %H:%M").to_string());
            let files = if wrote_yaml {
                vec![(id.to_string(), yaml_content.to_string())]
            } else {
                vec![]
            };
            self.commit_subscriptions_unlocked(&current, next, files, wrote_yaml)
                .await?
        };
        if wrote_yaml && cfg.settings.auto_close_connections {
            let _ = self.core.close_all_connections(&cfg).await;
        }
        Ok(())
    }

    pub async fn activate_single_subscription(&self, id: &str) -> ServiceResult<()> {
        store::validate_sub_id(id).map_err(|e| ServiceError::bad_request(e.to_string()))?;
        let cfg = {
            let _sub_lock = self.sub_mutation_lock.lock().await;
            let current = self.config_clone().await;
            if !current.subscriptions.iter().any(|s| s.id == id) {
                return Err(ServiceError::not_found("未找到对应的订阅记录"));
            }
            let mut next = current.clone();
            next.settings.active_single_sub_id = Some(id.to_string());
            self.commit_subscriptions_unlocked(&current, next, vec![], true)
                .await?
        };
        if cfg.settings.auto_close_connections {
            let _ = self.core.close_all_connections(&cfg).await;
        }
        Ok(())
    }

    pub fn inspect_subscription_config(id: &str) -> ServiceResult<SubscriptionInspection> {
        store::validate_sub_id(id).map_err(|e| ServiceError::bad_request(e.to_string()))?;
        Ok(config_gen::inspect_subscription_yaml(id))
    }

    pub async fn delete_subscription(&self, id: &str) -> ServiceResult<()> {
        store::validate_sub_id(id).map_err(|e| ServiceError::bad_request(e.to_string()))?;
        let cached_path = store::provider_file_path(id);
        let prev_yaml = if cached_path.is_file() {
            std::fs::read_to_string(&cached_path).ok()
        } else {
            None
        };
        let (prev_cfg, removed, cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            let before = guard.subscriptions.len();
            guard.subscriptions.retain(|s| s.id != id);
            guard.subscription_changes.remove(id);
            let removed = guard.subscriptions.len() < before;
            if guard.settings.active_single_sub_id.as_deref() == Some(id) {
                guard.settings.active_single_sub_id =
                    guard.subscriptions.first().map(|s| s.id.clone());
            }
            for grp in &mut guard.proxy_groups {
                grp.subscription_ids.retain(|sid| sid != id);
            }
            if guard.subscriptions.is_empty()
                && guard
                    .proxy_groups
                    .iter()
                    .all(|g| models::is_builtin_group_id(&g.id))
            {
                guard.proxy_groups.clear();
            }
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, removed, guard.clone())
        };

        if removed && cached_path.exists() {
            let _ = std::fs::remove_file(&cached_path);
        }
        if removed {
            let resolved_path = store::resolved_provider_file_path(id);
            if resolved_path.exists() {
                let _ = std::fs::remove_file(&resolved_path);
            }
        }

        if let Err(e) = self.core.reload_config(&cfg).await {
            if let Some(raw) = prev_yaml {
                let _ = store::write_uploaded_provider_content(id, &raw);
            }
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }
        if removed && cfg.settings.auto_close_connections {
            let _ = self.core.close_all_connections(&cfg).await;
        }
        Ok(())
    }

    pub async fn toggle_subscription(&self, id: &str, enabled: bool) -> ServiceResult<()> {
        let cfg = {
            let _sub_lock = self.sub_mutation_lock.lock().await;
            let current = self.config_clone().await;
            let mut next = current.clone();
            let Some(sub) = next.subscriptions.iter_mut().find(|s| s.id == id) else {
                return Err(ServiceError::not_found("未找到对应的订阅记录"));
            };
            sub.enabled = enabled;
            if enabled && next.settings.use_client_rules && next.proxy_groups.is_empty() {
                next.proxy_groups = models::default_proxy_groups();
            }
            // Only require newly enabled sub verification when enabling; disabling must never be blocked.
            self.commit_subscriptions_unlocked(&current, next, vec![], enabled)
                .await?
        };
        if !enabled && cfg.settings.auto_close_connections {
            let _ = self.core.close_all_connections(&cfg).await;
        }
        Ok(())
    }

    pub async fn set_subscription_update_proxy(
        &self,
        id: &str,
        update_proxy: Option<String>,
    ) -> ServiceResult<()> {
        store::validate_sub_id(id).map_err(|e| ServiceError::bad_request(e.to_string()))?;
        let normalized = Self::normalize_update_proxy(update_proxy)?;
        let (prev_cfg, cfg, needs_reload) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            let Some(sub) = guard.subscriptions.iter_mut().find(|s| s.id == id) else {
                return Err(ServiceError::not_found("未找到对应的订阅记录"));
            };
            if sub.kind != "http" {
                return Err(ServiceError::bad_request("本地文件订阅不支持配置远程更新代理"));
            }
            let was_direct = sub
                .update_proxy
                .as_deref()
                .map(|v| v.eq_ignore_ascii_case("DIRECT"))
                .unwrap_or(false);
            let now_direct = normalized
                .as_deref()
                .map(|v| v.eq_ignore_ascii_case("DIRECT"))
                .unwrap_or(false);
            sub.update_proxy = normalized;
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, guard.clone(), was_direct != now_direct)
        };
        if needs_reload {
            if let Err(e) = self.core.reload_config(&cfg).await {
                self.rollback_config(prev_cfg).await;
                return Err(ServiceError::internal(e.to_string()));
            }
        }
        Ok(())
    }

    pub async fn refresh_single_http_subscription(
        &self,
        sub_id: &str,
        override_proxy: Option<String>,
    ) -> ServiceResult<(bool, Option<String>)> {
        store::validate_sub_id(sub_id).map_err(|e| ServiceError::bad_request(e.to_string()))?;
        let cfg = self.config_clone().await;
        let sub = cfg.subscriptions.iter().find(|s| s.id == sub_id)
            .ok_or_else(|| ServiceError::not_found("未找到该订阅"))?;
        if sub.kind != "http" {
            return Ok((false, None));
        }
        let (count, used) = self.refresh_batch(&cfg, vec![sub], Self::normalize_update_proxy(override_proxy)?).await?;
        Ok((count > 0, used))
    }

    pub async fn refresh_providers(&self) -> ServiceResult<usize> {
        self.refresh_active(false).await
    }

    pub async fn refresh_due_providers(&self) -> ServiceResult<usize> {
        self.refresh_active(true).await
    }

    async fn refresh_active(&self, due_only: bool) -> ServiceResult<usize> {
        const AUTO_REFRESH_FAILURE_BACKOFF_SECS: u64 = 900; // 15 min backoff after failed auto-refresh
        let cfg = self.config_clone().await;
        let active = cfg.active_single_subscription();
        let backoff = self.refresh_backoff.lock().await.clone();
        let targets = cfg
            .subscriptions
            .iter()
            .filter(|s| {
                let enabled = if cfg.settings.use_client_rules {
                    s.enabled
                } else {
                    active.is_some_and(|a| a.id == s.id)
                };
                if !enabled || s.kind != "http" {
                    return false;
                }
                if !due_only {
                    return true;
                }
                if s.interval == 0 {
                    return false;
                }
                if backoff
                    .get(&s.id)
                    .is_some_and(|at| at.elapsed().as_secs() < AUTO_REFRESH_FAILURE_BACKOFF_SECS)
                {
                    return false;
                }
                match provider_modified(&s.id) {
                    Some(t) => match t.elapsed() {
                        Ok(age) => age.as_secs() >= s.interval.max(300),
                        // Future mtime (e.g. OpenWrt RTC 1970 before NTP sync): do not trigger refresh storm
                        Err(_) => false,
                    },
                    None => true,
                }
            })
            .collect();
        self.refresh_batch(&cfg, targets, None).await.map(|(n, _)| n)
    }

    async fn refresh_batch(
        &self,
        cfg: &AppConfig,
        targets: Vec<&Subscription>,
        override_proxy: Option<String>,
    ) -> ServiceResult<(usize, Option<String>)> {
        let mut candidates = Vec::new();
        let mut errors = Vec::new();
        let mut failed_ids = Vec::new();
        let mut used = None;
        for sub in targets {
            store::validate_sub_id(&sub.id).map_err(|e| ServiceError::bad_request(e.to_string()))?;
            let modified = provider_modified(&sub.id);
            let proxy = override_proxy.as_deref().or(sub.update_proxy.as_deref());
            let fetched = self
                .fetch_subscription_with_proxy(cfg, &sub.url, proxy, &sub.name)
                .await;
            let (meta, used_proxy) = match fetched {
                Ok(result) => result,
                Err(e) => {
                    failed_ids.push(sub.id.clone());
                    errors.push(e.to_string());
                    continue;
                }
            };
            let Some(raw) = meta.body else {
                failed_ids.push(sub.id.clone());
                errors.push(format!("订阅「{}」拉取失败", sub.name));
                continue;
            };
            if let Err(e) = sub_fetch::validate_provider(&raw, !cfg.settings.use_client_rules).await
            {
                failed_ids.push(sub.id.clone());
                errors.push(format!("订阅「{}」：{}", sub.name, e));
                continue;
            }
            candidates.push((sub, modified, raw, meta.traffic_info));
            used = used_proxy;
        }

        if !failed_ids.is_empty() {
            let mut bo = self.refresh_backoff.lock().await;
            let now = std::time::Instant::now();
            for fid in failed_ids {
                bo.insert(fid, now);
            }
        }

        // A slow network response must not overwrite an edit or newer refresh.
        let _sub_lock = self.sub_mutation_lock.lock().await;
        let current = self.config_clone().await;
        let mut next = current.clone();
        let mut files = Vec::new();
        let mut succeeded_ids = Vec::new();
        for (sub, modified, raw, info) in candidates {
            let Some(item) = next.subscriptions.iter_mut().find(|s| {
                s.id == sub.id
                    && s.url == sub.url
                    && s.kind == sub.kind
                    && s.update_proxy == sub.update_proxy
                    && s.enabled == sub.enabled
                    && next.settings.use_client_rules == cfg.settings.use_client_rules
                    && provider_modified(&s.id) == modified
            }) else {
                errors.push(format!("订阅「{}」已变化，忽略过期响应", sub.name));
                continue;
            };
            item.updated_at = Some(Local::now().format("%Y-%m-%d %H:%M").to_string());
            if info.is_some() {
                item.traffic_info = info;
            }
            succeeded_ids.push(sub.id.clone());
            files.push((sub.id.clone(), raw));
        }
        let count = files.len();
        if !errors.is_empty() {
            let message = errors.join("；");
            self.core
                .push_log("warn", format!("{}。保留原订阅缓存", message))
                .await;
            if count == 0 {
                return Err(ServiceError::bad_gateway(message));
            }
        }
        if count > 0 {
            self.commit_subscriptions_unlocked(&current, next, files, true)
                .await?;
            let mut bo = self.refresh_backoff.lock().await;
            for sid in succeeded_ids {
                bo.remove(&sid);
            }
        }
        Ok((count, used))
    }

    // ---------- Proxy Groups & Rules ----------

    pub async fn save_proxy_group(&self, mut group: CustomProxyGroup) -> ServiceResult<()> {
        if group.name.trim().is_empty() {
            return Err(ServiceError::bad_request("分组名称不能为空"));
        }
        group.name = group.name.trim().to_string();
        if group.name.contains(',') || group.name.contains('\n') || group.name.contains('\r') {
            return Err(ServiceError::bad_request("分组名称不能包含逗号或换行符"));
        }
        let upper = group.name.to_uppercase();
        if matches!(
            upper.as_str(),
            "DIRECT" | "REJECT" | "REJECT-DROP" | "PASS" | "COMPATIBLE" | "GLOBAL"
        ) || matches!(group.name.as_str(), "主力自动" | "备用自动")
        {
            return Err(ServiceError::bad_request(format!(
                "「{}」为内核保留名称，请换一个分组名",
                group.name
            )));
        }
        if group.id.trim().is_empty() {
            group.id = format!("grp-{}", &Uuid::new_v4().to_string()[..8]);
        }
        let mut cleaned_nodes: Vec<String> = Vec::new();
        let mut seen_nodes: std::collections::HashSet<String> = std::collections::HashSet::new();
        for raw_node in &group.selected_nodes {
            if raw_node.contains('\n') || raw_node.contains('\r') {
                return Err(ServiceError::bad_request("指定节点名称不能包含换行符"));
            }
            let trimmed = raw_node.trim();
            if !trimmed.is_empty() && seen_nodes.insert(trimmed.to_string()) {
                cleaned_nodes.push(trimmed.to_string());
            }
        }
        group.selected_nodes = cleaned_nodes;
        if !group.selected_nodes.is_empty() {
            group.filter.clear();
        } else if !group.filter.trim().is_empty() {
            regex::Regex::new(group.filter.trim()).map_err(|e| {
                ServiceError::bad_request(format!("节点过滤正则表达式语法无效: {}", e))
            })?;
        }

        let (prev_cfg, cfg, edited_old_name) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            if guard
                .proxy_groups
                .iter()
                .any(|g| g.id != group.id && g.name == group.name)
            {
                return Err(ServiceError::bad_request(format!(
                    "代理分组「{}」已存在，请使用不同名称",
                    group.name
                )));
            }
            let mut old_name_opt = None;
            if let Some(existing) = guard.proxy_groups.iter_mut().find(|g| g.id == group.id) {
                let old_name = existing.name.clone();
                old_name_opt = Some(old_name.clone());
                *existing = group.clone();
                if old_name != group.name {
                    for r in &mut guard.rules {
                        if r.action == old_name {
                            r.action = group.name.clone();
                        }
                    }
                    for dp in &mut guard.device_policies {
                        if dp.action == old_name {
                            dp.action = group.name.clone();
                        }
                    }
                    for cn in &mut guard.custom_nodes {
                        if cn.dialer_proxy.as_deref() == Some(old_name.as_str()) {
                            cn.dialer_proxy = Some(group.name.clone());
                        }
                        for tg in &mut cn.target_groups {
                            if tg == &old_name {
                                *tg = group.name.clone();
                            }
                        }
                    }
                    for sub in &mut guard.subscriptions {
                        if sub.update_proxy.as_deref() == Some(old_name.as_str()) {
                            sub.update_proxy = Some(group.name.clone());
                        }
                    }
                }
            } else {
                guard.proxy_groups.push(group);
            }
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, guard.clone(), old_name_opt)
        };

        if let Err(e) = self.core.reload_config(&cfg).await {
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }
        if let Some(old_name) = edited_old_name {
            if cfg.settings.auto_close_connections {
                let _ = self.core.close_connections_by_group(&cfg, &old_name).await;
            }
        }
        Ok(())
    }

    pub async fn reorder_proxy_groups(&self, ids: Vec<String>) -> ServiceResult<()> {
        let (prev_cfg, cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            let mut reordered = Vec::with_capacity(guard.proxy_groups.len());
            for id in &ids {
                if let Some(pos) = guard.proxy_groups.iter().position(|g| &g.id == id) {
                    reordered.push(guard.proxy_groups.remove(pos));
                }
            }
            reordered.extend(guard.proxy_groups.drain(..));
            guard.proxy_groups = reordered;
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, guard.clone())
        };

        if let Err(e) = self.core.reload_config(&cfg).await {
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }
        Ok(())
    }

    pub async fn reorder_single_sub_groups(
        &self,
        sub_id: String,
        names: Vec<String>,
    ) -> ServiceResult<()> {
        let mut guard = self.config.lock().await;
        guard.settings.single_sub_group_orders.insert(sub_id, names);
        store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
        Ok(())
    }

    pub async fn delete_proxy_group(&self, id: &str) -> ServiceResult<()> {
        let (prev_cfg, cfg, removed_name) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            if guard.proxy_groups.len() <= 1 {
                return Err(ServiceError::bad_request("至少需保留 1 个主策略分组"));
            }
            let removed_name = guard
                .proxy_groups
                .iter()
                .find(|g| g.id == id)
                .map(|g| g.name.clone());
            guard.proxy_groups.retain(|g| g.id != id);
            if let Some(ref rname) = removed_name {
                let fallback_target = models::resolve_primary_proxy_target_name(&guard.proxy_groups)
                    .unwrap_or("DIRECT")
                    .to_string();
                for r in &mut guard.rules {
                    if r.action == *rname {
                        r.action = fallback_target.clone();
                    }
                }
                for dp in &mut guard.device_policies {
                    if dp.action == *rname {
                        dp.action = fallback_target.clone();
                    }
                }
                for cn in &mut guard.custom_nodes {
                    cn.target_groups.retain(|tg| tg != rname);
                    if cn.dialer_proxy.as_deref() == Some(rname.as_str()) {
                        cn.dialer_proxy = None;
                    }
                }
                for sub in &mut guard.subscriptions {
                    if sub.update_proxy.as_deref() == Some(rname.as_str()) {
                        sub.update_proxy = None;
                    }
                }
            }
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, guard.clone(), removed_name)
        };

        if let Err(e) = self.core.reload_config(&cfg).await {
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }
        if let Some(rname) = removed_name {
            if cfg.settings.auto_close_connections {
                let _ = self.core.close_connections_by_group(&cfg, &rname).await;
            }
        }
        Ok(())
    }

    pub async fn apply_builtin_ruleset(&self) -> ServiceResult<()> {
        let (prev_cfg, cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            if !guard.subscriptions.is_empty() {
                let old_group_names: std::collections::HashSet<String> = guard
                    .proxy_groups
                    .iter()
                    .map(|g| g.name.clone())
                    .collect();
                let next_groups = models::default_proxy_groups();
                let next_group_names: std::collections::HashSet<String> =
                    next_groups.iter().map(|g| g.name.clone()).collect();
                for sub in &mut guard.subscriptions {
                    if let Some(ref up) = sub.update_proxy {
                        if old_group_names.contains(up) && !next_group_names.contains(up) {
                            sub.update_proxy = None;
                        }
                    }
                }
                guard.proxy_groups = next_groups;
            }
            let custom_rules: Vec<CustomRule> = guard
                .rules
                .iter()
                .filter(|r| !r.id.starts_with("builtin-"))
                .cloned()
                .collect();
            let mut next_rules = models::default_rules();
            if !custom_rules.is_empty() {
                for (offset, cr) in custom_rules.into_iter().enumerate() {
                    next_rules.insert(offset, cr);
                }
            }
            guard.rules = next_rules;
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, guard.clone())
        };

        if let Err(e) = self.core.reload_config(&cfg).await {
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }
        if cfg.settings.auto_close_connections {
            let _ = self.core.close_all_connections(&cfg).await;
        }
        Ok(())
    }

    pub async fn get_rule_providers(&self) -> ServiceResult<Vec<RuleProviderItem>> {
        let cfg = self.config.lock().await.clone();
        let live = self.core.get_rule_providers(&cfg).await.unwrap_or_default();
        tokio::task::spawn_blocking(move || merge_builtin_rule_providers(live))
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))
    }

    pub async fn update_rule_provider(&self, name: &str) -> ServiceResult<Vec<RuleProviderItem>> {
        let cfg = self.config.lock().await.clone();
        self.core
            .update_rule_provider(&cfg, name)
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))?;
        #[cfg(feature = "desktop-tools")]
        mrs::invalidate_cache(name);
        let live = self.core.get_rule_providers(&cfg).await.unwrap_or_default();
        tokio::task::spawn_blocking(move || merge_builtin_rule_providers(live))
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))
    }

    #[cfg(feature = "desktop-tools")]
    pub async fn query_ruleset_entries(
        &self,
        name: String,
        query: String,
        offset: usize,
        limit: usize,
    ) -> ServiceResult<RuleSetEntriesPage> {
        tokio::task::spawn_blocking(move || mrs::query_ruleset_entries(&name, &query, offset, limit))
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))?
            .map_err(|e| {
                let msg = e.to_string();
                if msg.contains("未知的内置规则集") {
                    ServiceError::not_found(msg)
                } else {
                    ServiceError::internal(msg)
                }
            })
    }

    #[cfg(feature = "desktop-tools")]
    pub async fn search_all_rulesets(
        &self,
        query: String,
        limit_per_set: usize,
    ) -> ServiceResult<Vec<RuleSetGlobalMatch>> {
        let cfg = self.config.lock().await.clone();
        tokio::task::spawn_blocking(move || mrs::search_all_rulesets(&cfg, &query, limit_per_set))
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))?
            .map_err(|e| ServiceError::internal(e.to_string()))
    }

    #[cfg(feature = "desktop-tools")]
    pub async fn get_system_processes(&self) -> ServiceResult<Vec<SystemAppProcess>> {
        tokio::task::spawn_blocking(sysproc::list_system_processes)
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))
    }

    pub async fn save_rule(&self, mut rule: CustomRule) -> ServiceResult<()> {
        rule.rule_type = rule.rule_type.trim().to_ascii_uppercase();
        if !matches!(
            rule.rule_type.as_str(),
            "DOMAIN"
                | "DOMAIN-SUFFIX"
                | "DOMAIN-KEYWORD"
                | "IP-CIDR"
                | "IP-CIDR6"
                | "GEOIP"
                | "GEOSITE"
                | "RULE-SET"
                | "PROCESS-NAME"
        ) {
            return Err(ServiceError::bad_request(format!(
                "不支持的规则类型: {}",
                rule.rule_type
            )));
        }

        rule.payload = rule.payload.trim().to_string();
        rule.action = rule.action.trim().to_string();
        if rule.payload.is_empty() {
            return Err(ServiceError::bad_request("匹配内容不能为空"));
        }
        if rule.payload.contains(',') || rule.payload.contains('\n') || rule.payload.contains('\r')
        {
            return Err(ServiceError::bad_request("匹配内容不能包含逗号或换行符"));
        }
        if rule.action.is_empty()
            || rule.action.contains(',')
            || rule.action.contains('\n')
            || rule.action.contains('\r')
        {
            return Err(ServiceError::bad_request("目标策略名称无效"));
        }

        match rule.rule_type.as_str() {
            "DOMAIN-SUFFIX" => {
                let stripped = rule
                    .payload
                    .strip_prefix("+.")
                    .or_else(|| rule.payload.strip_prefix('.'))
                    .unwrap_or(&rule.payload)
                    .trim()
                    .to_string();
                if stripped.is_empty() {
                    return Err(ServiceError::bad_request("域名后缀不能为空"));
                }
                rule.payload = stripped;
            }
            "IP-CIDR" => {
                let Some(norm) = models::normalize_ip_cidr(&rule.payload) else {
                    return Err(ServiceError::bad_request(
                        "请输入有效的 IPv4 地址或网段（如 10.0.0.0/8 或 1.1.1.1/32）",
                    ));
                };
                if norm.contains(':') {
                    return Err(ServiceError::bad_request(
                        "IPv6 地址请将规则类型选择为 IP-CIDR6",
                    ));
                }
                rule.payload = norm;
            }
            "IP-CIDR6" => {
                let Some(norm) = models::normalize_ip_cidr(&rule.payload) else {
                    return Err(ServiceError::bad_request(
                        "请输入有效的 IPv6 地址或网段（如 2408:8000::/20）",
                    ));
                };
                if !norm.contains(':') {
                    return Err(ServiceError::bad_request(
                        "IPv4 地址请将规则类型选择为 IP-CIDR",
                    ));
                }
                rule.payload = norm;
            }
            "RULE-SET" => {
                if config_gen::builtin_ruleset_spec(&rule.payload).is_none() {
                    return Err(ServiceError::bad_request(format!(
                        "未知的内置规则集: {}",
                        rule.payload
                    )));
                }
            }
            _ => {}
        }

        if rule.id.trim().is_empty() {
            rule.id = format!("rule-{}", &Uuid::new_v4().to_string()[..8]);
        }

        let (prev_cfg, cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            if let Some(existing) = guard.rules.iter_mut().find(|r| r.id == rule.id) {
                *existing = rule;
            } else {
                guard.rules.insert(0, rule);
            }
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, guard.clone())
        };

        if let Err(e) = self.core.reload_config(&cfg).await {
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }
        if cfg.settings.auto_close_connections {
            let _ = self.core.close_all_connections(&cfg).await;
        }
        Ok(())
    }

    pub async fn toggle_rule(&self, id: &str, enabled: bool) -> ServiceResult<()> {
        let (prev_cfg, cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            if let Some(r) = guard.rules.iter_mut().find(|r| r.id == id) {
                r.enabled = enabled;
            }
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, guard.clone())
        };

        if let Err(e) = self.core.reload_config(&cfg).await {
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }
        if cfg.settings.auto_close_connections {
            let _ = self.core.close_all_connections(&cfg).await;
        }
        Ok(())
    }

    pub async fn delete_rule(&self, id: &str) -> ServiceResult<()> {
        let (prev_cfg, cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            guard.rules.retain(|r| r.id != id);
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, guard.clone())
        };

        if let Err(e) = self.core.reload_config(&cfg).await {
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }
        if cfg.settings.auto_close_connections {
            let _ = self.core.close_all_connections(&cfg).await;
        }
        Ok(())
    }

    // ---------- LAN Device Routing Policies ----------

    pub async fn save_device_policy(&self, mut policy: DevicePolicy) -> ServiceResult<()> {
        let raw_ip = policy.ip.trim().to_string();
        let Some(norm_cidr) = models::normalize_ip_cidr(&raw_ip) else {
            return Err(ServiceError::bad_request(
                "请输入有效的 IPv4/IPv6 地址或网段（如 192.168.1.50 或 192.168.1.0/24）",
            ));
        };
        policy.ip = norm_cidr
            .strip_suffix("/32")
            .filter(|s| s.parse::<Ipv4Addr>().is_ok())
            .or_else(|| {
                norm_cidr
                    .strip_suffix("/128")
                    .filter(|s| s.parse::<Ipv6Addr>().is_ok())
            })
            .unwrap_or(&norm_cidr)
            .to_string();
        policy.mac = policy.mac.trim().to_ascii_lowercase();
        policy.name = policy.name.trim().to_string();
        policy.action = policy.action.trim().to_string();

        let is_follow = policy.action.is_empty() || policy.action.eq_ignore_ascii_case("FOLLOW");
        if is_follow {
            policy.action = "FOLLOW".to_string();
            policy.enabled = false;
        } else {
            policy.enabled = true;
        }

        let target_ip = policy.ip.clone();
        let (prev_cfg, cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            let existing_idx = guard.device_policies.iter().position(|p| {
                (!policy.id.trim().is_empty() && p.id == policy.id)
                    || p.ip == policy.ip
                    || (!policy.mac.is_empty()
                        && !p.mac.is_empty()
                        && p.mac.eq_ignore_ascii_case(&policy.mac))
            });

            if is_follow && policy.name.is_empty() {
                if let Some(idx) = existing_idx {
                    guard.device_policies.remove(idx);
                }
            } else if let Some(idx) = existing_idx {
                let keep_id = guard.device_policies[idx].id.clone();
                policy.id = keep_id;
                guard.device_policies[idx] = policy;
            } else {
                if policy.id.trim().is_empty() {
                    policy.id = format!("dev-{}", &Uuid::new_v4().to_string()[..8]);
                }
                guard.device_policies.insert(0, policy);
            }

            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, guard.clone())
        };

        if let Err(e) = self.core.reload_config(&cfg).await {
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }
        if cfg.settings.auto_close_connections {
            let _ = self
                .core
                .close_connections_by_source_ip(&cfg, &target_ip)
                .await;
        }
        Ok(())
    }

    pub async fn delete_device_policy(&self, id: &str) -> ServiceResult<()> {
        let (prev_cfg, removed_ip, cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            let removed_ip = guard
                .device_policies
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.ip.clone());
            guard.device_policies.retain(|p| p.id != id);
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, removed_ip, guard.clone())
        };

        if let Err(e) = self.core.reload_config(&cfg).await {
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }
        if let Some(ip) = removed_ip {
            if cfg.settings.auto_close_connections {
                let _ = self.core.close_connections_by_source_ip(&cfg, &ip).await;
            }
        }
        Ok(())
    }

    // ---------- Proxies, Traffic, Connections, Logs, YAML ----------

    pub async fn get_proxies(&self) -> ServiceResult<ProxiesOverview> {
        let cfg = self.config.lock().await.clone();
        self.core
            .get_proxies(&cfg)
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))
    }

    pub async fn select_proxy(&self, group: &str, name: &str) -> ServiceResult<()> {
        let cfg = self.config.lock().await.clone();
        self.core
            .select_proxy(&cfg, group, name)
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))?;
        if cfg.settings.auto_close_connections {
            let _ = self.core.close_connections_by_group(&cfg, group).await;
        }
        Ok(())
    }

    pub async fn test_group_delay(&self, group: &str) -> ServiceResult<HashMap<String, u64>> {
        let cfg = self.config.lock().await.clone();
        self.core
            .test_group_delay(&cfg, group)
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))
    }

    pub async fn test_proxy_delay(&self, name: &str) -> ServiceResult<Option<u64>> {
        let cfg = self.config.lock().await.clone();
        self.core
            .test_proxy_delay(&cfg, name)
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))
    }

    pub async fn test_proxy_delay_batch(&self, name: &str) -> ServiceResult<Option<u64>> {
        let cfg = self.config.lock().await.clone();
        self.core
            .test_proxy_delay_with_opts(&cfg, name, 3500, false)
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))
    }

    pub async fn get_traffic(&self) -> TrafficSnapshot {
        let cfg = self.config.lock().await.clone();
        self.core.get_traffic_once(&cfg).await
    }

    pub async fn get_traffic_stats(&self, days: usize) -> TrafficStatsSnapshot {
        self.core.get_traffic_stats(days).await
    }

    pub async fn clear_traffic_stats(&self) -> ServiceResult<()> {
        self.core
            .clear_traffic_stats()
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))
    }

    pub async fn get_connections(&self) -> ServiceResult<ConnectionsSnapshot> {
        let cfg = self.config.lock().await.clone();
        self.core
            .get_connections(&cfg)
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))
    }

    pub async fn close_connection(&self, id: &str) -> ServiceResult<()> {
        let cfg = self.config.lock().await.clone();
        self.core
            .close_connection(&cfg, id)
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))
    }

    pub async fn close_all_connections(&self) -> ServiceResult<()> {
        let cfg = self.config.lock().await.clone();
        self.core
            .close_all_connections(&cfg)
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))
    }

    pub async fn get_logs(&self) -> Vec<LogEntry> {
        self.core.get_logs().await
    }

    pub async fn clear_logs(&self) {
        self.core.clear_logs().await;
    }

    pub async fn get_generated_yaml(&self) -> ServiceResult<String> {
        let cfg = self.config.lock().await.clone();
        config_gen::generate_mihomo_yaml_readonly(&cfg, &store::runtime_dir())
            .map_err(|e| ServiceError::internal(e.to_string()))
    }

    // ---------- Updates ----------

    pub async fn check_app_update(
        &self,
        platform_override: Option<&str>,
    ) -> ServiceResult<AppUpdateInfo> {
        let cfg = self.config.lock().await.clone();
        let (running, _) = self.core.is_running().await;
        updater::check_app_update_for_target(&cfg, running, Some(&self.core), platform_override)
            .await
            .map_err(|e| ServiceError::bad_gateway(e.to_string()))
    }

    pub async fn download_app_update(
        &self,
        download_url: &str,
        asset_name: &str,
    ) -> ServiceResult<DownloadedUpdateResult> {
        let cfg = self.config.lock().await.clone();
        let (running, _) = self.core.is_running().await;
        updater::download_app_update(&cfg, running, download_url, asset_name)
            .await
            .map_err(|e| ServiceError::internal(e.to_string()))
    }

    pub async fn check_core_update(
        &self,
        tun_perm: TunPermissionInfo,
    ) -> ServiceResult<CoreUpdateInfo> {
        let cfg = self.config.lock().await.clone();
        let status = self.core.status(&cfg, tun_perm).await;
        let cur_ver = status.version.unwrap_or_else(|| {
            MihomoManager::find_binary()
                .and_then(|bin| {
                    let mut cmd = Command::new(bin);
                    cmd.arg("-v");
                    #[cfg(target_os = "windows")]
                    {
                        use std::os::windows::process::CommandExt;
                        cmd.creation_flags(0x08000000);
                    }
                    cmd.output().ok()
                })
                .filter(|o| o.status.success())
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .and_then(|s| s.lines().next().map(|l| l.trim().to_string()))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "v0.0.0".to_string())
        });
        updater::check_core_update(&cfg, status.running, Some(&self.core), &cur_ver)
            .await
            .map_err(|e| ServiceError::bad_gateway(e.to_string()))
    }

    pub async fn upgrade_mihomo_core<F>(
        &self,
        check_tun_ready: F,
        restart_after: bool,
    ) -> ServiceResult<(AppConfig, String, bool)>
    where
        F: Fn(&Path) -> bool,
    {
        let cfg = self.config.lock().await.clone();
        let (new_version, tun_needs_regrant) =
            updater::upgrade_mihomo_core(&cfg, &self.core, check_tun_ready, restart_after)
                .await
                .map_err(|e| ServiceError::internal(e.to_string()))?;
        if tun_needs_regrant {
            let mut guard = self.config.lock().await;
            guard.settings.enable_tun = false;
            let _ = store::save_config(&guard);
        }
        Ok((cfg, new_version, tun_needs_regrant))
    }

    // ---------- Feature 4: Custom / Chained Nodes (dialer-proxy & standalone URI) ----------

    pub fn parse_node_uris(&self, raw_input: &str) -> Vec<ParsedNodePreview> {
        node_uri::parse_node_uris_preview(raw_input)
    }

    pub async fn save_custom_node(
        &self,
        mut node: CustomNode,
        select_after_save: bool,
    ) -> ServiceResult<CustomNode> {
        node.name = node.name.trim().to_string();
        if node.name.is_empty() {
            return Err(ServiceError::bad_request("请填写节点名称"));
        }
        if node.name.contains('\n') || node.name.contains('\r') {
            return Err(ServiceError::bad_request("节点名称不能包含换行符"));
        }
        if matches!(
            node.name.to_ascii_uppercase().as_str(),
            "DIRECT" | "REJECT" | "GLOBAL" | "COMPATIBLE" | "PASS"
        ) || node.name == config_gen::PROBE_GROUP_NAME
            || node.name.starts_with("__MioRelay_")
        {
            return Err(ServiceError::bad_request(format!(
                "「{}」为内核保留名称，请换一个节点名",
                node.name
            )));
        }
        node.source = if node.source.trim().eq_ignore_ascii_case("existing") {
            "existing".to_string()
        } else {
            "uri".to_string()
        };
        node.dialer_proxy = node
            .dialer_proxy
            .as_deref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if node.dialer_proxy.as_deref() == Some(node.name.as_str()) {
            return Err(ServiceError::bad_request("前置中转节点不能指向自身"));
        }
        node.comment = node.comment.trim().to_string();
        let mut clean_groups = Vec::new();
        let mut seen_g = std::collections::HashSet::new();
        for g in &node.target_groups {
            let t = g.trim();
            if !t.is_empty() && seen_g.insert(t.to_string()) {
                clean_groups.push(t.to_string());
            }
        }
        if let Some(ref dp) = node.dialer_proxy {
            if clean_groups.iter().any(|g| g == dp) {
                return Err(ServiceError::bad_request(format!(
                    "目标分组不能与前置中转分组「{}」相同，否则会造成代理死循环",
                    dp
                )));
            }
        }
        {
            let cfg_check = self.config.lock().await;
            if cfg_check.proxy_groups.iter().any(|g| g.name == node.name) {
                return Err(ServiceError::bad_request(format!(
                    "节点名称「{}」与现有策略分组重名，请换一个名称",
                    node.name
                )));
            }
        }
        node.target_groups = clean_groups;

        if node.source == "uri" {
            let (parsed_name, proto, server, port, normalized_uri, _, _) =
                node_uri::parse_single_uri_to_yaml(&node.uri)
                    .map_err(|e| ServiceError::bad_request(e.to_string()))?;
            if node.name.is_empty() {
                node.name = parsed_name;
            }
            node.uri = normalized_uri;
            node.protocol = proto;
            node.server = server;
            node.port = port;
            node.source_subscription_id = None;
            node.source_node_name = None;
        } else {
            if let Some(ref sid) = node.source_subscription_id {
                if !sid.trim().is_empty() {
                    store::validate_sub_id(sid).map_err(|e| ServiceError::bad_request(e.to_string()))?;
                }
            }
            let src_node = node
                .source_node_name
                .as_deref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ServiceError::bad_request("请选择一个已有订阅节点作为落地节点"))?
                .to_string();
            let cfg_snap = self.config.lock().await.clone();
            let rdir = store::runtime_dir();
            let (_, proto, server, port) = node_uri::clone_existing_subscription_proxy(
                &rdir,
                &cfg_snap,
                node.source_subscription_id.as_deref(),
                &src_node,
            )
            .ok_or_else(|| {
                ServiceError::bad_request(format!(
                    "未在本地订阅缓存中找到节点「{}」，请先刷新对应订阅后重试",
                    src_node
                ))
            })?;
            node.source_node_name = Some(src_node);
            node.protocol = proto;
            node.server = server;
            node.port = port;
            node.uri.clear();
        }

        if node.id.trim().is_empty() {
            node.id = format!("cn-{}", &Uuid::new_v4().to_string()[..8]);
        }

        let (prev_cfg, cfg, saved_node) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            if guard
                .custom_nodes
                .iter()
                .any(|n| n.id != node.id && n.name == node.name)
            {
                return Err(ServiceError::bad_request(format!(
                    "节点「{}」已存在，请使用不同名称",
                    node.name
                )));
            }
            if let Some(existing) = guard.custom_nodes.iter_mut().find(|n| n.id == node.id) {
                let old_name = existing.name.clone();
                *existing = node.clone();
                if old_name != node.name {
                    for other in &mut guard.custom_nodes {
                        if other.id != node.id
                            && other.dialer_proxy.as_deref() == Some(old_name.as_str())
                        {
                            other.dialer_proxy = Some(node.name.clone());
                        }
                    }
                    for sub in &mut guard.subscriptions {
                        if sub.update_proxy.as_deref() == Some(old_name.as_str()) {
                            sub.update_proxy = Some(node.name.clone());
                        }
                    }
                }
            } else {
                guard.custom_nodes.push(node.clone());
            }
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, guard.clone(), node)
        };

        if let Err(e) = self.core.reload_config(&cfg).await {
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }

        if select_after_save && saved_node.enabled {
            for tg in &saved_node.target_groups {
                let _ = self.core.select_proxy(&cfg, tg, &saved_node.name).await;
            }
        }
        Ok(saved_node)
    }

    pub async fn toggle_custom_node(&self, id: &str, enabled: bool) -> ServiceResult<()> {
        let (prev_cfg, cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            let Some(item) = guard.custom_nodes.iter_mut().find(|n| n.id == id) else {
                return Err(ServiceError::not_found("未找到该自建/链式节点"));
            };
            item.enabled = enabled;
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, guard.clone())
        };
        if let Err(e) = self.core.reload_config(&cfg).await {
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }
        Ok(())
    }

    pub async fn delete_custom_node(&self, id: &str) -> ServiceResult<()> {
        let (prev_cfg, cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            let before = guard.custom_nodes.len();
            let removed_name = guard
                .custom_nodes
                .iter()
                .find(|n| n.id == id)
                .map(|n| n.name.clone());
            guard.custom_nodes.retain(|n| n.id != id);
            if guard.custom_nodes.len() == before {
                return Err(ServiceError::not_found("未找到该自建/链式节点"));
            }
            if let Some(rname) = removed_name {
                for other in &mut guard.custom_nodes {
                    if other.dialer_proxy.as_deref() == Some(rname.as_str()) {
                        other.dialer_proxy = None;
                    }
                }
                for sub in &mut guard.subscriptions {
                    if sub.update_proxy.as_deref() == Some(rname.as_str()) {
                        sub.update_proxy = None;
                    }
                }
            }
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, guard.clone())
        };
        if let Err(e) = self.core.reload_config(&cfg).await {
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }
        Ok(())
    }

    // ---------- Feature 1: Route Simulation & Single-Node Exit / Unlock Probe ----------

    pub async fn test_route(&self, req: RouteTestRequest) -> ServiceResult<RouteTestResult> {
        let cfg = self.config.lock().await.clone();
        diagnostics::test_route(&cfg, &self.core, &req)
            .await
            .map_err(|e| ServiceError::bad_request(e.to_string()))
    }

    pub async fn probe_node_exit(&self, node_name: &str) -> ServiceResult<NodeExitProbeResult> {
        let cfg = self.config.lock().await.clone();
        diagnostics::probe_node_exit(&cfg, &self.core, node_name)
            .await
            .map_err(|e| ServiceError::bad_gateway(e.to_string()))
    }

    pub async fn run_leak_test(&self) -> ServiceResult<LeakTestResult> {
        let cfg = self.config.lock().await.clone();
        diagnostics::run_leak_test(&cfg, &self.core)
            .await
            .map_err(|e| ServiceError::bad_gateway(e.to_string()))
    }

    // ---------- Feature 2: Encrypted Local Backup & WebDAV Cross-Device Sync ----------

    pub async fn export_backup(
        &self,
        scopes: BackupScopes,
        passphrase: Option<String>,
    ) -> ServiceResult<BackupExportResult> {
        let cfg = self.config.lock().await.clone();
        sync::export_backup(&cfg, &scopes, passphrase.as_deref())
            .map_err(|e| ServiceError::internal(e.to_string()))
    }

    /// Safe variant for MCP: scrubs private subscription tokens, custom-node URIs, and WebDAV
    /// credentials before serializing, and never dumps raw local provider YAML credentials.
    pub async fn export_backup_redacted_for_mcp(
        &self,
        mut scopes: BackupScopes,
        passphrase: Option<String>,
    ) -> ServiceResult<BackupExportResult> {
        let cfg = self.config.lock().await.redacted_for_mcp();
        scopes.include_local_yaml = false;
        sync::export_backup(&cfg, &scopes, passphrase.as_deref())
            .map_err(|e| ServiceError::internal(e.to_string()))
    }

    pub async fn inspect_backup(
        &self,
        raw_json: &str,
        passphrase: Option<String>,
    ) -> ServiceResult<BackupInspectResult> {
        let cfg = self.config.lock().await.clone();
        sync::inspect_backup(raw_json, passphrase.as_deref(), &cfg)
            .map_err(|e| ServiceError::bad_request(e.to_string()))
    }

    pub async fn import_backup(
        &self,
        raw_json: &str,
        passphrase: Option<String>,
        mode: &str,
        scopes: BackupScopes,
    ) -> ServiceResult<String> {
        let _sub_lock = self.sub_mutation_lock.lock().await;
        let prev_cfg = self.config_clone().await;
        let mut next_cfg = prev_cfg.clone();
        let (yamls, source_platform) = sync::apply_backup_to_config(
            raw_json,
            passphrase.as_deref(),
            mode,
            &scopes,
            &mut next_cfg,
        )
        .map_err(|e| ServiceError::bad_request(e.to_string()))?;

        let yaml_list: Vec<(String, String)> = yamls.into_iter().collect();
        let mut prev_provider_files: Vec<(String, Option<String>)> =
            Vec::with_capacity(yaml_list.len());
        for (sid, new_raw) in &yaml_list {
            store::validate_sub_id(sid).map_err(|e| ServiceError::bad_request(e.to_string()))?;
            let p = store::provider_file_path(sid);
            let old = if p.is_file() {
                std::fs::read_to_string(&p).ok()
            } else {
                None
            };
            // Allow single-sub external providers when importing backup across modes
            sub_fetch::validate_provider(new_raw, true)
                .await
                .map_err(ServiceError::bad_request)?;
            next_cfg
                .subscription_changes
                .insert(sid.clone(), sub_fetch::changes(old.as_deref().unwrap_or(""), new_raw));
            prev_provider_files.push((sid.clone(), old));
        }
        for (written, (sid, content)) in yaml_list.iter().enumerate() {
            if let Err(e) = store::write_uploaded_provider_content(sid, content) {
                if let Err(err) = restore_provider_files(&prev_provider_files[..written]) {
                    return Err(ServiceError::internal(format!(
                        "写入备份订阅失败：{e}。恢复旧缓存失败：{err}"
                    )));
                }
                return Err(ServiceError::internal(e.to_string()));
            }
        }

        next_cfg.webdav.last_sync_at =
            Some(Local::now().format("%Y-%m-%d %H:%M:%S").to_string());
        next_cfg.webdav.last_sync_action = Some("import".to_string());
        next_cfg.webdav.last_sync_device = Some(source_platform.clone());
        if let Err(e) = store::save_config(&next_cfg) {
            if let Err(err) = restore_provider_files(&prev_provider_files) {
                return Err(ServiceError::internal(format!(
                    "保存配置失败：{e}。恢复旧缓存失败：{err}"
                )));
            }
            return Err(ServiceError::internal(e.to_string()));
        }
        {
            let mut guard = self.config.lock().await;
            *guard = next_cfg.clone();
        }

        if let Err(e) = self.core.reload_config(&next_cfg).await {
            let restored = restore_provider_files(&prev_provider_files);
            self.rollback_config(prev_cfg).await;
            if let Err(err) = restored {
                return Err(ServiceError::internal(format!(
                    "配置导入后内核重载失败：{e}。恢复旧缓存失败：{err}"
                )));
            }
            return Err(ServiceError::internal(format!(
                "配置导入后内核重载失败（已自动回滚）: {}",
                e
            )));
        }
        Ok(source_platform)
    }

    pub async fn save_webdav_config(&self, mut webdav: WebDavSyncConfig) -> ServiceResult<()> {
        webdav.url = webdav.url.trim().to_string();
        webdav.username = webdav.username.trim().to_string();
        webdav.file_name = webdav.file_name.trim().to_string();
        if webdav.file_name.is_empty() {
            webdav.file_name = "mio-sync.json".to_string();
        }
        if webdav.file_name.contains("..")
            || webdav.file_name.contains('/')
            || webdav.file_name.contains('\\')
        {
            return Err(ServiceError::bad_request(
                "同步文件名只能为单个文件名，不能包含路径分隔符",
            ));
        }
        if !webdav.url.is_empty() {
            let parsed = url::Url::parse(&webdav.url)
                .map_err(|_| ServiceError::bad_request("WebDAV 地址格式无效"))?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err(ServiceError::bad_request("WebDAV 仅支持 http:// 或 https://"));
            }
        }
        let mut guard = self.config.lock().await;
        if webdav.password == "********" {
            if same_webdav_origin_and_user(&guard.webdav, &webdav) {
                webdav.password = guard.webdav.password.clone();
            } else {
                return Err(ServiceError::bad_request(
                    "修改 WebDAV 服务器地址或用户名后请重新填写密码",
                ));
            }
        }
        // Preserve previous sync metadata
        webdav.last_sync_at = guard.webdav.last_sync_at.clone();
        webdav.last_sync_action = guard.webdav.last_sync_action.clone();
        webdav.last_sync_device = guard.webdav.last_sync_device.clone();
        guard.webdav = webdav;
        store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
        Ok(())
    }

    pub async fn test_webdav(&self, mut webdav: WebDavSyncConfig) -> ServiceResult<WebDavTestResult> {
        let cfg = self.config.lock().await.clone();
        if webdav.password == "********" {
            if same_webdav_origin_and_user(&cfg.webdav, &webdav) {
                webdav.password = cfg.webdav.password.clone();
            } else {
                return Err(ServiceError::bad_request(
                    "修改 WebDAV 服务器地址或用户名后请重新填写密码再测试",
                ));
            }
        }
        let (running, _) = self.core.is_running().await;
        sync::test_webdav(&cfg, running, &webdav)
            .await
            .map_err(|e| ServiceError::bad_gateway(e.to_string()))
    }

    pub async fn push_webdav(
        &self,
        webdav: WebDavSyncConfig,
        scopes: BackupScopes,
        passphrase: Option<String>,
    ) -> ServiceResult<WebDavSyncResult> {
        self.save_webdav_config(webdav).await?;
        let cfg = self.config.lock().await.clone();
        let resolved_webdav = cfg.webdav.clone();
        let (running, _) = self.core.is_running().await;
        let res = sync::push_webdav(&cfg, running, &resolved_webdav, &scopes, passphrase.as_deref())
            .await
            .map_err(|e| ServiceError::bad_gateway(e.to_string()))?;
        {
            let mut guard = self.config.lock().await;
            guard.webdav.last_sync_at = Some(res.synced_at.clone());
            guard.webdav.last_sync_action = Some("push".to_string());
            let _ = store::save_config(&guard);
        }
        Ok(res)
    }

    pub async fn pull_webdav_inspect(
        &self,
        webdav: WebDavSyncConfig,
        passphrase: Option<String>,
    ) -> ServiceResult<WebDavSyncResult> {
        self.save_webdav_config(webdav.clone()).await?;
        let cfg = self.config.lock().await.clone();
        let resolved_webdav = cfg.webdav.clone();
        let (running, _) = self.core.is_running().await;
        sync::pull_webdav_inspect(&cfg, running, &resolved_webdav, passphrase.as_deref())
            .await
            .map_err(|e| ServiceError::bad_gateway(e.to_string()))
    }

    // ---------- Global YAML Override & Local API / AI Guide ----------

    pub async fn get_global_override(&self) -> GlobalOverrideConfig {
        self.config.lock().await.global_override.clone()
    }

    pub async fn validate_global_override(
        &self,
        yaml: String,
        enabled: bool,
    ) -> GlobalOverrideValidationResult {
        let cfg = self.config.lock().await.clone();
        override_yaml::validate_override_with_core(&cfg, &yaml, enabled).await
    }

    pub async fn save_global_override(
        &self,
        yaml: String,
        enabled: bool,
    ) -> ServiceResult<GlobalOverrideValidationResult> {
        let validation = if enabled {
            let cfg_snapshot = self.config.lock().await.clone();
            let v = override_yaml::validate_override_with_core(&cfg_snapshot, &yaml, true).await;
            if !v.valid {
                let detail = v
                    .error_detail
                    .as_deref()
                    .map(|d| format!("{}：{}", v.message, d))
                    .unwrap_or_else(|| v.message.clone());
                return Err(ServiceError::bad_request(detail));
            }
            v
        } else {
            if yaml.len() > 512 * 1024 {
                return Err(ServiceError::bad_request("全局覆写 YAML 过大（最大支持 512 KB）"));
            }
            GlobalOverrideValidationResult {
                valid: true,
                core_checked: false,
                message: "已关闭 YAML 全局覆写（原覆写文本已保留，暂不生效）".to_string(),
                warnings: Vec::new(),
                applied_keys: Vec::new(),
                error_detail: None,
            }
        };

        let (prev_cfg, new_cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            guard.global_override = GlobalOverrideConfig { enabled, yaml };
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, guard.clone())
        };

        let (running, _) = self.core.is_running().await;
        if running {
            if let Err(e) = self.core.reload_config(&new_cfg).await {
                self.rollback_config(prev_cfg).await;
                return Err(ServiceError::internal(format!(
                    "应用全局覆写重载失败（已自动回滚）: {}",
                    e
                )));
            }
            if new_cfg.settings.auto_close_connections {
                let _ = self.core.close_all_connections(&new_cfg).await;
            }
        } else if let Err(e) = config_gen::write_mihomo_config(&new_cfg) {
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(format!(
                "写入生效 YAML 失败（已自动回滚）: {}",
                e
            )));
        }

        Ok(validation)
    }

    pub async fn regenerate_local_api_token(&self) -> ServiceResult<String> {
        let new_token = models::generate_local_api_token();
        let mut guard = self.config.lock().await;
        guard.settings.local_api_token = new_token.clone();
        store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
        Ok(new_token)
    }

    pub async fn render_ai_guide(
        &self,
        api_base_url: String,
        is_openwrt: bool,
        section: Option<&str>,
    ) -> String {
        let cfg = self.config.lock().await.clone();
        let (core_running, _) = self.core.is_running().await;
        let core_version = if core_running {
            self.core.fetch_version(&cfg).await.ok()
        } else {
            MihomoManager::find_binary().and_then(|bin| {
                let mut cmd = Command::new(bin);
                cmd.arg("-v");
                #[cfg(target_os = "windows")]
                {
                    use std::os::windows::process::CommandExt;
                    cmd.creation_flags(0x08000000);
                }
                cmd.output()
                    .ok()
                    .filter(|o| o.status.success())
                    .and_then(|o| String::from_utf8(o.stdout).ok())
                    .and_then(|s| s.lines().next().map(|l| l.trim().to_string()))
                    .filter(|s| !s.is_empty())
            })
        };

        // Gather active proxy group names from live Mihomo if running, otherwise from config
        let mut active_groups: Vec<String> = Vec::new();
        if core_running {
            if let Ok(ov) = self.get_proxies().await {
                active_groups = ov
                    .groups
                    .into_iter()
                    .map(|g| g.name)
                    .filter(|n| !n.starts_with("__Mio"))
                    .collect();
            }
        }
        if active_groups.is_empty() {
            if cfg.settings.use_client_rules {
                active_groups = cfg.proxy_groups.iter().map(|g| g.name.clone()).collect();
            } else if let Some(sid) = cfg
                .settings
                .active_single_sub_id
                .as_deref()
                .or_else(|| cfg.subscriptions.first().map(|s| s.id.as_str()))
            {
                let insp = config_gen::inspect_subscription_yaml(sid);
                active_groups = insp.groups.into_iter().map(|g| g.name).collect();
            }
        }

        if section
            .map(|s| s.trim().eq_ignore_ascii_case("yaml"))
            .unwrap_or(false)
        {
            return ai_guide::render_yaml_override_guide(&cfg, &active_groups);
        }

        let platform = if is_openwrt {
            format!("openwrt ({}-{})", std::env::consts::OS, std::env::consts::ARCH)
        } else {
            format!("desktop ({}-{})", std::env::consts::OS, std::env::consts::ARCH)
        };

        ai_guide::render_full_ai_guide(
            &cfg,
            &ai_guide::AiGuideRuntimeContext {
                platform,
                app_version: env!("CARGO_PKG_VERSION").to_string(),
                core_version,
                core_running,
                api_base_url,
                active_groups,
                is_openwrt,
            },
        )
    }
}

fn provider_modified(id: &str) -> Option<std::time::SystemTime> {
    store::provider_file_path(id).metadata().ok()?.modified().ok()
}

fn restore_provider_files(prev_files: &[(String, Option<String>)]) -> anyhow::Result<()> {
    let mut failed = Vec::new();
    for (sid, old_content) in prev_files {
        let result = match old_content {
            Some(raw) => store::write_uploaded_provider_content(sid, raw).map(|_| ()),
            None => match std::fs::remove_file(store::provider_file_path(sid)) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other.map_err(Into::into),
            }
        };
        if result.is_err() { failed.push(sid.as_str()); }
    }
    if !failed.is_empty() { anyhow::bail!("未能恢复订阅缓存 {}", failed.join(", ")); }
    Ok(())
}

fn same_webdav_origin_and_user(saved: &WebDavSyncConfig, incoming: &WebDavSyncConfig) -> bool {
    if saved.username.trim() != incoming.username.trim() {
        return false;
    }
    let Ok(u1) = url::Url::parse(saved.url.trim()) else {
        return false;
    };
    let Ok(u2) = url::Url::parse(incoming.url.trim()) else {
        return false;
    };
    u1.scheme() == u2.scheme()
        && u1.host_str() == u2.host_str()
        && u1.port_or_known_default() == u2.port_or_known_default()
}

fn merge_builtin_rule_providers(live: Vec<RuleProviderItem>) -> Vec<RuleProviderItem> {
    let mut live_map: HashMap<String, RuleProviderItem> = live
        .into_iter()
        .map(|item| (item.name.clone(), item))
        .collect();

    let mut merged =
        Vec::with_capacity(config_gen::all_builtin_ruleset_specs().len() + live_map.len());
    for spec in config_gen::all_builtin_ruleset_specs() {
        if let Some(mut item) = live_map.remove(spec.name) {
            #[cfg(feature = "desktop-tools")]
            if item.rule_count == 0 {
                let (cnt, upd) = mrs::peek_ruleset_header(spec);
                item.rule_count = cnt;
                if item.updated_at.is_none() {
                    item.updated_at = upd;
                }
            }
            #[cfg(not(feature = "desktop-tools"))]
            let _ = &mut item;
            merged.push(item);
        } else {
            #[cfg(feature = "desktop-tools")]
            let (cnt, upd) = mrs::peek_ruleset_header(spec);
            #[cfg(not(feature = "desktop-tools"))]
            let (cnt, upd): (usize, Option<String>) = (0, None);
            merged.push(RuleProviderItem {
                name: spec.name.to_string(),
                behavior: spec.behavior.to_string(),
                rule_count: cnt,
                updated_at: upd,
                vehicle_type: "Builtin".to_string(),
            });
        }
    }

    let mut extras: Vec<RuleProviderItem> = live_map.into_values().collect();
    extras.sort_by(|a, b| a.name.cmp(&b.name));
    merged.extend(extras);
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_service() -> (AppService, std::path::PathBuf, std::sync::MutexGuard<'static, ()>) {
        let guard = store::TEST_DATA_DIR_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join(format!("kaze-service-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        std::env::set_var("KAZE_DATA_DIR", &tmp);
        let cfg = AppConfig::default();
        store::save_config(&cfg).unwrap();
        let svc = AppService::new(
            Arc::new(Mutex::new(cfg)),
            Arc::new(MihomoManager::new()),
        );
        (svc, tmp, guard)
    }

    #[tokio::test]
    async fn partial_write_restores_only_files_already_replaced() {
        let (svc, tmp, _guard) = make_test_service();
        store::write_uploaded_provider_content("first", "original").unwrap();
        let untouched = store::write_uploaded_provider_content("last", "other").unwrap();
        let link = tmp.join("original-last");
        std::fs::hard_link(&untouched, &link).unwrap();
        let cfg = svc.config_clone().await;
        let next = cfg.clone();
        let files = vec![
            ("first".into(), "edited".into()),
            ("invalid id".into(), "rejected".into()),
            ("last".into(), "not reached".into()),
        ];
        assert!(svc
            .commit_subscriptions_unlocked(&cfg, next, files, true)
            .await
            .is_err());
        assert_eq!(store::read_provider_content("first"), "original");
        std::fs::write(link, "same file").unwrap();
        assert_eq!(store::read_provider_content("last"), "same file");
        assert!(svc.config_clone().await.subscription_changes.is_empty());
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[tokio::test]
    async fn invalid_subscription_does_not_replace_metadata_or_cache() {
        let (svc, tmp, _guard) = make_test_service();
        let raw = "proxies: [{name: A, type: http, server: 127.0.0.1, port: 8080, password: PRIVATE}]";
        svc.save_uploaded_subscription("sub-test".into(),"before".into(),"test.yaml".into(),raw.into(),
            "primary".into(),String::new(),true).await.unwrap();
        let previous = svc.config_clone().await;
        let change = &previous.subscription_changes["sub-test"];
        assert_eq!((change.added,change.total),(1,1));
        assert!(!serde_json::to_string(change).unwrap().contains("PRIVATE"));
        for bad in ["proxies: []","proxies: [{name: COMPATIBLE, type: compatible}]","not: ["] {
            assert!(svc.save_subscription_yaml("sub-test","after","",600,bad,None,false).await.is_err());
            let current = svc.config_clone().await;
            assert_eq!(current.subscriptions[0].name,"before");
            assert_eq!(current.subscription_changes["sub-test"].revision,change.revision);
            assert_eq!(store::read_provider_content("sub-test"),raw);
        }
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[tokio::test]
    async fn save_toggle_delete_rule_and_validation() {
        let (svc, tmp, _lock) = make_test_service();

        let bad = svc
            .save_rule(CustomRule {
                id: String::new(),
                rule_type: "DOMAIN".to_string(),
                payload: "bad,comma.com".to_string(),
                action: "DIRECT".to_string(),
                enabled: true,
                comment: String::new(),
                no_resolve: false,
            })
            .await;
        assert!(matches!(bad, Err(ServiceError::BadRequest(_))));

        svc.save_rule(CustomRule {
            id: "rule-test1".to_string(),
            rule_type: "PROCESS-NAME".to_string(),
            payload: "curl".to_string(),
            action: "DIRECT".to_string(),
            enabled: true,
            comment: "curl direct".to_string(),
            no_resolve: false,
        })
        .await
        .unwrap();

        // Bare IPv4 / IPv6 normalization & type mismatch rejection
        svc.save_rule(CustomRule {
            id: "rule-v4".to_string(),
            rule_type: "IP-CIDR".to_string(),
            payload: "1.1.1.1".to_string(),
            action: "DIRECT".to_string(),
            enabled: true,
            comment: String::new(),
            no_resolve: true,
        })
        .await
        .unwrap();
        assert_eq!(
            svc.config_clone()
                .await
                .rules
                .iter()
                .find(|r| r.id == "rule-v4")
                .unwrap()
                .payload,
            "1.1.1.1/32"
        );

        let bad_v6_in_v4 = svc
            .save_rule(CustomRule {
                id: String::new(),
                rule_type: "IP-CIDR".to_string(),
                payload: "2408:8000::/20".to_string(),
                action: "DIRECT".to_string(),
                enabled: true,
                comment: String::new(),
                no_resolve: true,
            })
            .await;
        assert!(matches!(bad_v6_in_v4, Err(ServiceError::BadRequest(_))));

        svc.save_rule(CustomRule {
            id: "rule-v6".to_string(),
            rule_type: "IP-CIDR6".to_string(),
            payload: "2408:8000::1".to_string(),
            action: "DIRECT".to_string(),
            enabled: true,
            comment: String::new(),
            no_resolve: true,
        })
        .await
        .unwrap();
        assert_eq!(
            svc.config_clone()
                .await
                .rules
                .iter()
                .find(|r| r.id == "rule-v6")
                .unwrap()
                .payload,
            "2408:8000::1/128"
        );

        let cfg = svc.config_clone().await;
        assert!(cfg.rules.iter().any(|r| r.id == "rule-test1" && r.enabled));

        svc.toggle_rule("rule-test1", false).await.unwrap();
        assert!(
            !svc.config_clone()
                .await
                .rules
                .iter()
                .find(|r| r.id == "rule-test1")
                .unwrap()
                .enabled
        );

        svc.delete_rule("rule-test1").await.unwrap();
        assert!(!svc.config_clone().await.rules.iter().any(|r| r.id == "rule-test1"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn proxy_group_rename_cascades_and_rejects_reserved_names() {
        let (svc, tmp, _lock) = make_test_service();
        {
            let mut g = svc.config.lock().await;
            g.proxy_groups = models::default_proxy_groups();
        }

        let reserved = svc
            .save_proxy_group(CustomProxyGroup {
                id: String::new(),
                name: "DIRECT".to_string(),
                group_type: "select".to_string(),
                test_url: String::new(),
                interval: 300,
                subscription_ids: vec![],
                selected_nodes: vec![],
                filter: String::new(),
                comment: String::new(),
            })
            .await;
        assert!(matches!(reserved, Err(ServiceError::BadRequest(_))));

        let bad_node = svc
            .save_proxy_group(CustomProxyGroup {
                id: String::new(),
                name: "非法节点名分组".to_string(),
                group_type: "select".to_string(),
                test_url: String::new(),
                interval: 300,
                subscription_ids: vec![],
                selected_nodes: vec!["HK-01\ninjected".to_string()],
                filter: String::new(),
                comment: String::new(),
            })
            .await;
        assert!(matches!(bad_node, Err(ServiceError::BadRequest(_))));

        svc.save_proxy_group(CustomProxyGroup {
            id: "grp-custom".to_string(),
            name: "原分组".to_string(),
            group_type: "select".to_string(),
            test_url: String::new(),
            interval: 300,
            subscription_ids: vec![],
            selected_nodes: vec![
                " HK-01 ".to_string(),
                "JP-01".to_string(),
                "HK-01".to_string(),
            ],
            filter: "should-be-cleared".to_string(),
            comment: String::new(),
        })
        .await
        .unwrap();
        {
            let cfg = svc.config_clone().await;
            let saved = cfg.proxy_groups.iter().find(|g| g.id == "grp-custom").unwrap();
            assert_eq!(saved.selected_nodes, vec!["HK-01", "JP-01"]);
            assert!(saved.filter.is_empty());
        }
        svc.save_rule(CustomRule {
            id: "rule-cascade".to_string(),
            rule_type: "DOMAIN".to_string(),
            payload: "example.org".to_string(),
            action: "原分组".to_string(),
            enabled: true,
            comment: String::new(),
            no_resolve: false,
        })
        .await
        .unwrap();

        // Rename cascades to referencing rules
        svc.save_proxy_group(CustomProxyGroup {
            id: "grp-custom".to_string(),
            name: "新分组".to_string(),
            group_type: "select".to_string(),
            test_url: String::new(),
            interval: 300,
            subscription_ids: vec![],
            selected_nodes: vec![],
            filter: String::new(),
            comment: String::new(),
        })
        .await
        .unwrap();

        let cfg = svc.config_clone().await;
        let rule = cfg.rules.iter().find(|r| r.id == "rule-cascade").unwrap();
        assert_eq!(rule.action, "新分组");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn device_policy_normalization_and_openwrt_file_security() {
        let (svc, tmp, _lock) = make_test_service();

        let bad_ip = svc
            .save_device_policy(DevicePolicy {
                id: String::new(),
                ip: "not-an-ip".to_string(),
                mac: String::new(),
                name: "bad".to_string(),
                action: "DIRECT".to_string(),
                enabled: true,
            })
            .await;
        assert!(matches!(bad_ip, Err(ServiceError::BadRequest(_))));

        svc.save_device_policy(DevicePolicy {
            id: String::new(),
            ip: "192.168.1.50/32".to_string(),
            mac: "AA:BB:CC:DD:EE:FF".to_string(),
            name: "NAS".to_string(),
            action: "DIRECT".to_string(),
            enabled: true,
        })
        .await
        .unwrap();
        let cfg = svc.config_clone().await;
        assert_eq!(cfg.device_policies.len(), 1);
        assert_eq!(cfg.device_policies[0].ip, "192.168.1.50");
        assert_eq!(cfg.device_policies[0].mac, "aa:bb:cc:dd:ee:ff");

        // OpenWrt security: disallow arbitrary local path copy
        let host_copy = svc
            .save_subscription(
                Subscription {
                    id: "sub-sec".to_string(),
                    name: "etc".to_string(),
                    kind: "file".to_string(),
                    url: "/etc/passwd".to_string(),
                    role: "primary".to_string(),
                    enabled: true,
                    interval: 86400,
                    prefix: String::new(),
                    updated_at: None,
                    traffic_info: None,
                    update_proxy: None,
                },
                false,
            )
            .await;
        assert!(matches!(host_copy, Err(ServiceError::BadRequest(_))));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
