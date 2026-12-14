use crate::mihomo::MihomoManager;
use crate::traffic_stats::TrafficStatsSnapshot;
use crate::models::{
    AppConfig, AppSettings, AppStateSnapshot, AppUpdateInfo, BackupExportResult,
    BackupInspectResult, BackupScopes, ConnectionsSnapshot, CoreUpdateInfo, CustomNode,
    CustomProxyGroup, CustomRule, DevicePolicy, DownloadedUpdateResult, GlobalOverrideConfig,
    GlobalOverrideValidationResult, LogEntry, NodeExitProbeResult, ParsedNodePreview,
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
}

impl AppService {
    pub fn new(config: Arc<Mutex<AppConfig>>, core: Arc<MihomoManager>) -> Self {
        Self { config, core }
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
                trimmed
                    .split("//")
                    .nth(1)
                    .and_then(|s| s.split('/').next())
                    .unwrap_or("新订阅")
                    .to_string()
            });

        let sub_id = format!("sub-{}", &Uuid::new_v4().to_string()[..8]);
        let had_written_cache = if let Some(ref yaml_body) = meta.body {
            store::write_uploaded_provider_content(&sub_id, yaml_body).is_ok()
        } else {
            false
        };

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

        let (prev_cfg, cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            if !guard.settings.use_client_rules {
                guard.settings.active_single_sub_id = Some(sub_id.clone());
            } else if guard.proxy_groups.is_empty() {
                guard.proxy_groups = models::default_proxy_groups();
            }
            guard.subscriptions.push(sub);
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, guard.clone())
        };

        if let Err(e) = self.core.reload_config(&cfg).await {
            if had_written_cache {
                let _ = std::fs::remove_file(store::provider_file_path(&sub_id));
            }
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }
        Ok(())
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

        let cached_path = store::provider_file_path(&sub.id);
        let had_prev_file = cached_path.is_file();
        let prev_yaml = if had_prev_file {
            std::fs::read_to_string(&cached_path).ok()
        } else {
            None
        };
        let mut copied_local_file = false;
        let sub_id_for_rollback = sub.id.clone();

        if sub.kind == "file" {
            sub.update_proxy = None;
            if allow_local_host_copy {
                let p = Path::new(sub.url.trim());
                if p.is_file() {
                    store::copy_local_provider_file(p, &sub.id)
                        .map_err(|e| ServiceError::internal(e.to_string()))?;
                    copied_local_file = true;
                } else if !had_prev_file {
                    return Err(ServiceError::bad_request("请先选择并上传本地订阅文件"));
                }
            } else {
                // Security: OpenWrt API never allows importing arbitrary host filesystem paths
                sub.url = updater::sanitize_filename(sub.url.trim());
                if !had_prev_file {
                    return Err(ServiceError::bad_request(
                        "请通过「上传本地配置」接口上传 YAML 内容",
                    ));
                }
            }
        } else if !sub.url.trim().starts_with("http://")
            && !sub.url.trim().starts_with("https://")
        {
            return Err(ServiceError::bad_request(
                "远程订阅地址必须以 http:// 或 https:// 开头",
            ));
        } else {
            sub.update_proxy = Self::normalize_update_proxy(sub.update_proxy)?;
        }
        sub.updated_at = Some(Local::now().format("%Y-%m-%d %H:%M").to_string());

        let restore_provider_file = || {
            if copied_local_file {
                if let Some(ref raw) = prev_yaml {
                    let _ = store::write_uploaded_provider_content(&sub_id_for_rollback, raw);
                } else if !had_prev_file {
                    let _ = std::fs::remove_file(&cached_path);
                }
            }
        };

        let (prev_cfg, cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            let mut next = prev.clone();
            if let Some(existing) = next.subscriptions.iter_mut().find(|s| s.id == sub.id) {
                *existing = sub;
            } else {
                next.subscriptions.push(sub);
            }
            if next.settings.use_client_rules
                && next.subscriptions.iter().any(|s| s.enabled)
                && next.proxy_groups.is_empty()
            {
                next.proxy_groups = models::default_proxy_groups();
            }
            if let Err(e) = store::save_config(&next) {
                restore_provider_file();
                return Err(ServiceError::internal(e.to_string()));
            }
            *guard = next.clone();
            (prev, next)
        };

        if let Err(e) = self.core.reload_config(&cfg).await {
            restore_provider_file();
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }
        Ok(())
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
        if content.trim().is_empty() {
            return Err(ServiceError::bad_request("上传的订阅文件内容为空"));
        }
        serde_yaml::from_str::<serde_yaml::Value>(&content)
            .map_err(|e| ServiceError::bad_request(format!("订阅 YAML 语法无效: {}", e)))?;

        let sub_id = if id.trim().is_empty() {
            format!("sub-{}", &Uuid::new_v4().to_string()[..8])
        } else {
            id
        };
        store::validate_sub_id(&sub_id).map_err(|e| ServiceError::bad_request(e.to_string()))?;

        let prev_yaml = store::read_provider_content(&sub_id);
        let had_prev_file = store::provider_file_path(&sub_id).is_file();
        store::write_uploaded_provider_content(&sub_id, &content)
            .map_err(|e| ServiceError::internal(e.to_string()))?;

        let sub = Subscription {
            id: sub_id.clone(),
            name: name.trim().to_string(),
            kind: "file".to_string(),
            url: if filename.trim().is_empty() {
                format!("{}.yaml", sub_id)
            } else {
                updater::sanitize_filename(filename.trim())
            },
            role: if role == "backup" {
                "backup".to_string()
            } else {
                "primary".to_string()
            },
            enabled: enable_now,
            interval: 86400,
            prefix,
            updated_at: Some(Local::now().format("%Y-%m-%d %H:%M").to_string()),
            traffic_info: sub_fetch::extract_traffic_info_from_yaml(&content),
            update_proxy: None,
        };

        let (prev_cfg, cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            if enable_now && !guard.settings.use_client_rules {
                guard.settings.active_single_sub_id = Some(sub_id.clone());
            } else if enable_now
                && guard.settings.use_client_rules
                && guard.proxy_groups.is_empty()
            {
                guard.proxy_groups = models::default_proxy_groups();
            }
            if let Some(existing) = guard.subscriptions.iter_mut().find(|s| s.id == sub.id) {
                *existing = sub;
            } else {
                guard.subscriptions.push(sub);
            }
            if guard.settings.use_client_rules
                && guard.subscriptions.iter().any(|s| s.enabled)
                && guard.proxy_groups.is_empty()
            {
                guard.proxy_groups = models::default_proxy_groups();
            }
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, guard.clone())
        };

        if let Err(e) = self.core.reload_config(&cfg).await {
            if had_prev_file {
                let _ = store::write_uploaded_provider_content(&sub_id, &prev_yaml);
            } else {
                let _ = std::fs::remove_file(store::provider_file_path(&sub_id));
            }
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }
        Ok(())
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
        if !yaml_content.trim().is_empty() {
            serde_yaml::from_str::<serde_yaml::Value>(yaml_content)
                .map_err(|e| ServiceError::bad_request(format!("YAML 语法校验失败: {}", e)))?;
        }

        let cached_path = store::provider_file_path(id);
        let had_prev_file = cached_path.is_file();
        let prev_yaml = if had_prev_file {
            std::fs::read_to_string(&cached_path).ok()
        } else {
            None
        };
        let wrote_yaml = !yaml_content.trim().is_empty();

        let restore_provider_file = || {
            if wrote_yaml {
                if let Some(ref raw) = prev_yaml {
                    let _ = store::write_uploaded_provider_content(id, raw);
                } else if !had_prev_file {
                    let _ = std::fs::remove_file(&cached_path);
                }
            }
        };

        let (prev_cfg, cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            let mut next = prev.clone();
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
                if !wrote_yaml && !had_prev_file {
                    return Err(ServiceError::bad_request(
                        "请通过「上传本地配置」接口上传 YAML 内容",
                    ));
                }
            }

            if wrote_yaml {
                store::write_uploaded_provider_content(id, yaml_content)
                    .map_err(|e| ServiceError::internal(e.to_string()))?;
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
            if let Err(e) = store::save_config(&next) {
                restore_provider_file();
                return Err(ServiceError::internal(e.to_string()));
            }
            *guard = next.clone();
            (prev, next)
        };

        if let Err(e) = self.core.reload_config(&cfg).await {
            restore_provider_file();
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }
        if wrote_yaml && cfg.settings.auto_close_connections {
            let _ = self.core.close_all_connections(&cfg).await;
        }
        Ok(())
    }

    pub async fn activate_single_subscription(&self, id: &str) -> ServiceResult<()> {
        store::validate_sub_id(id).map_err(|e| ServiceError::bad_request(e.to_string()))?;
        let (prev_cfg, cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            if !guard.subscriptions.iter().any(|s| s.id == id) {
                return Err(ServiceError::not_found("未找到对应的订阅记录"));
            }
            guard.settings.active_single_sub_id = Some(id.to_string());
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
        let (prev_cfg, cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            let Some(sub) = guard.subscriptions.iter_mut().find(|s| s.id == id) else {
                return Err(ServiceError::not_found("未找到对应的订阅记录"));
            };
            sub.enabled = enabled;
            if enabled && guard.settings.use_client_rules && guard.proxy_groups.is_empty() {
                guard.proxy_groups = models::default_proxy_groups();
            }
            store::save_config(&guard).map_err(|e| ServiceError::internal(e.to_string()))?;
            (prev, guard.clone())
        };

        if let Err(e) = self.core.reload_config(&cfg).await {
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }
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
        let override_normalized = Self::normalize_update_proxy(override_proxy)?;
        let (cfg_snapshot, sub) = {
            let cfg = self.config.lock().await;
            let sub = cfg
                .subscriptions
                .iter()
                .find(|s| s.id == sub_id)
                .cloned()
                .ok_or_else(|| ServiceError::not_found("未找到该订阅"))?;
            (cfg.clone(), sub)
        };

        if sub.kind != "http" {
            return Ok((false, None));
        }

        let effective_proxy = override_normalized.or_else(|| sub.update_proxy.clone());
        let (meta, used_proxy) = self
            .fetch_subscription_with_proxy(
                &cfg_snapshot,
                &sub.url,
                effective_proxy.as_deref(),
                &sub.name,
            )
            .await?;

        let Some(yaml_text) = meta.body else {
            return Err(ServiceError::bad_gateway(format!(
                "拉取订阅「{}」失败，请检查链接或网络",
                sub.name
            )));
        };
        let prev_path = store::provider_file_path(&sub.id);
        let prev_yaml = if prev_path.is_file() {
            std::fs::read_to_string(&prev_path).ok()
        } else {
            None
        };
        store::write_uploaded_provider_content(&sub.id, &yaml_text)
            .map_err(|e| ServiceError::internal(e.to_string()))?;

        let now = Local::now().format("%Y-%m-%d %H:%M").to_string();
        let (prev_cfg, cfg) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            if let Some(item) = guard.subscriptions.iter_mut().find(|s| s.id == sub.id) {
                item.updated_at = Some(now);
                if meta.traffic_info.is_some() {
                    item.traffic_info = meta.traffic_info;
                }
            }
            let _ = store::save_config(&guard);
            (prev, guard.clone())
        };

        if let Err(e) = self.core.reload_config(&cfg).await {
            if let Some(raw) = prev_yaml {
                let _ = store::write_uploaded_provider_content(&sub.id, &raw);
            } else {
                let _ = std::fs::remove_file(&prev_path);
            }
            self.rollback_config(prev_cfg).await;
            return Err(ServiceError::internal(e.to_string()));
        }
        Ok((true, used_proxy))
    }

    pub async fn refresh_providers(&self) -> ServiceResult<usize> {
        let cfg = self.config.lock().await.clone();

        if !cfg.settings.use_client_rules {
            let active_id = cfg
                .settings
                .active_single_sub_id
                .clone()
                .or_else(|| cfg.subscriptions.iter().find(|s| s.enabled).map(|s| s.id.clone()))
                .or_else(|| cfg.subscriptions.first().map(|s| s.id.clone()));
            if let Some(sid) = active_id {
                let (refreshed, _) = self.refresh_single_http_subscription(&sid, None).await?;
                if refreshed {
                    return Ok(1);
                }
            }
            return Ok(0);
        }

        let custom_http_ids: Vec<String> = cfg
            .subscriptions
            .iter()
            .filter(|s| {
                s.enabled
                    && s.kind == "http"
                    && s.update_proxy
                        .as_deref()
                        .map(|v| !v.trim().is_empty())
                        .unwrap_or(false)
            })
            .map(|s| s.id.clone())
            .collect();

        if custom_http_ids.is_empty() {
            let count = self
                .core
                .refresh_providers(&cfg)
                .await
                .map_err(|e| ServiceError::internal(e.to_string()))?;

            if count > 0 {
                let now = Local::now().format("%Y-%m-%d %H:%M").to_string();
                let live_infos = self
                    .core
                    .get_proxies(&cfg)
                    .await
                    .map(|o| o.subscription_infos)
                    .unwrap_or_default();
                let next_cfg = {
                    let mut guard = self.config.lock().await;
                    for sub in guard.subscriptions.iter_mut().filter(|s| s.enabled) {
                        sub.updated_at = Some(now.clone());
                        if let Some(info) = live_infos.get(&sub.id) {
                            sub.traffic_info = Some(info.clone());
                        }
                    }
                    let _ = store::save_config(&guard);
                    guard.clone()
                };
                let _ = self.core.reload_config(&next_cfg).await;
            }
            return Ok(count);
        }

        let mut refreshed_total = 0usize;
        let mut errors: Vec<String> = Vec::new();
        for sid in &custom_http_ids {
            match self.refresh_single_http_subscription(sid, None).await {
                Ok((true, _)) => refreshed_total += 1,
                Ok((false, _)) => {}
                Err(e) => errors.push(e.to_string()),
            }
        }

        let latest_cfg = self.config.lock().await.clone();
        let default_http_ids: Vec<String> = latest_cfg
            .subscriptions
            .iter()
            .filter(|s| {
                s.enabled
                    && s.kind == "http"
                    && !custom_http_ids.iter().any(|cid| cid == &s.id)
            })
            .map(|s| s.id.clone())
            .collect();

        let mut default_refreshed_ids: Vec<String> = Vec::new();
        for sid in &default_http_ids {
            match self.core.refresh_single_provider(&latest_cfg, sid).await {
                Ok(true) => {
                    refreshed_total += 1;
                    default_refreshed_ids.push(sid.clone());
                }
                Ok(false) => {}
                Err(e) => errors.push(format!("{}: {}", sid, e)),
            }
        }

        if !default_refreshed_ids.is_empty() {
            let now = Local::now().format("%Y-%m-%d %H:%M").to_string();
            let live_infos = self
                .core
                .get_proxies(&latest_cfg)
                .await
                .map(|o| o.subscription_infos)
                .unwrap_or_default();
            let next_cfg = {
                let mut guard = self.config.lock().await;
                for sub in guard
                    .subscriptions
                    .iter_mut()
                    .filter(|s| default_refreshed_ids.iter().any(|id| id == &s.id))
                {
                    sub.updated_at = Some(now.clone());
                    if let Some(info) = live_infos.get(&sub.id) {
                        sub.traffic_info = Some(info.clone());
                    }
                }
                let _ = store::save_config(&guard);
                guard.clone()
            };
            let _ = self.core.reload_config(&next_cfg).await;
        }

        if refreshed_total == 0 && !errors.is_empty() {
            return Err(ServiceError::bad_gateway(errors.join("；")));
        }
        Ok(refreshed_total)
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
                let fallback_target = guard
                    .proxy_groups
                    .first()
                    .map(|g| g.name.clone())
                    .unwrap_or_else(|| "DIRECT".to_string());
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
        config_gen::generate_mihomo_yaml(&cfg, &store::runtime_dir())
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
        let (prev_cfg, new_cfg, prev_provider_files, source_platform) = {
            let mut guard = self.config.lock().await;
            let prev = guard.clone();
            let mut next_cfg = guard.clone();
            let (yamls, src_plat) = sync::apply_backup_to_config(
                raw_json,
                passphrase.as_deref(),
                mode,
                &scopes,
                &mut next_cfg,
            )
            .map_err(|e| ServiceError::bad_request(e.to_string()))?;

            let mut prev_files: Vec<(String, Option<String>)> = Vec::with_capacity(yamls.len());
            for sid in yamls.keys() {
                store::validate_sub_id(sid).map_err(|e| ServiceError::bad_request(e.to_string()))?;
                let p = store::provider_file_path(sid);
                let old = if p.is_file() {
                    std::fs::read_to_string(&p).ok()
                } else {
                    None
                };
                prev_files.push((sid.clone(), old));
            }
            for (sid, content) in &yamls {
                if let Err(e) = store::write_uploaded_provider_content(sid, content) {
                    restore_provider_files(&prev_files);
                    return Err(ServiceError::internal(e.to_string()));
                }
            }

            next_cfg.webdav.last_sync_at =
                Some(Local::now().format("%Y-%m-%d %H:%M:%S").to_string());
            next_cfg.webdav.last_sync_action = Some("import".to_string());
            next_cfg.webdav.last_sync_device = Some(src_plat.clone());
            if let Err(e) = store::save_config(&next_cfg) {
                restore_provider_files(&prev_files);
                return Err(ServiceError::internal(e.to_string()));
            }
            *guard = next_cfg.clone();
            (prev, next_cfg, prev_files, src_plat)
        };

        if let Err(e) = self.core.reload_config(&new_cfg).await {
            restore_provider_files(&prev_provider_files);
            self.rollback_config(prev_cfg).await;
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

fn restore_provider_files(prev_files: &[(String, Option<String>)]) {
    for (sid, old_content) in prev_files {
        let p = store::provider_file_path(sid);
        match old_content {
            Some(raw) => {
                let _ = std::fs::write(&p, raw);
            }
            None => {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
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
