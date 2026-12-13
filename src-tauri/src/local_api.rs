use crate::sysproxy;
use axum::extract::{Path as AxumPath, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use kaze_core::config_gen;
use kaze_core::mihomo::MihomoManager;
use kaze_core::models::{
    AppConfig, AppStateSnapshot, BackupExportResult, BackupScopes, ConnectionsSnapshot, CustomNode,
    CustomProxyGroup, CustomRule, GlobalOverrideConfig, GlobalOverrideValidationResult,
    LocalApiStatus, LogEntry, NodeExitProbeResult, ParsedNodePreview, ProxiesOverview,
    RouteTestRequest, RouteTestResult, RuleProviderItem, RuleSetEntriesPage, RuleSetGlobalMatch,
    Subscription, SubscriptionInspection, SubscriptionYamlPayload, TrafficSnapshot,
};
use kaze_core::mcp::{handle_mcp_request, McpRuntimeInfo};
use kaze_core::service::{AppService, ServiceError};
use kaze_core::traffic_stats::TrafficStatsSnapshot;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::{oneshot, Mutex};
use tower_http::limit::RequestBodyLimitLayer;

const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone)]
struct LocalApiState {
    service: AppService,
    bind_port: u16,
}

struct LocalApiRuntime {
    running: bool,
    bind_addr: String,
    port: u16,
    allow_lan: bool,
    last_error: Option<String>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Default for LocalApiRuntime {
    fn default() -> Self {
        Self {
            running: false,
            bind_addr: "127.0.0.1:19198".to_string(),
            port: 19198,
            allow_lan: false,
            last_error: None,
            shutdown_tx: None,
            task: None,
        }
    }
}

#[derive(Clone, Default)]
pub struct LocalApiManager {
    inner: Arc<Mutex<LocalApiRuntime>>,
    lifecycle_lock: Arc<Mutex<()>>,
}

impl LocalApiManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn status(&self, cfg: &AppConfig) -> LocalApiStatus {
        let rt = self.inner.lock().await;
        let expected_host = if cfg.settings.local_api_allow_lan {
            "0.0.0.0"
        } else {
            "127.0.0.1"
        };
        LocalApiStatus {
            enabled: cfg.settings.local_api_enabled,
            running: rt.running,
            bind_addr: if rt.running {
                rt.bind_addr.clone()
            } else {
                format!("{}:{}", expected_host, cfg.settings.local_api_port)
            },
            port: if rt.running {
                rt.port
            } else {
                cfg.settings.local_api_port
            },
            allow_lan: cfg.settings.local_api_allow_lan,
            last_error: rt.last_error.clone(),
        }
    }

    async fn stop_unlocked(&self) {
        let (tx, handle) = {
            let mut rt = self.inner.lock().await;
            rt.running = false;
            (rt.shutdown_tx.take(), rt.task.take())
        };
        if let Some(tx) = tx {
            let _ = tx.send(());
        }
        if let Some(mut handle) = handle {
            if tokio::time::timeout(std::time::Duration::from_secs(2), &mut handle)
                .await
                .is_err()
            {
                handle.abort();
            }
        }
    }

    pub async fn stop(&self) {
        let _guard = self.lifecycle_lock.lock().await;
        self.stop_unlocked().await;
    }

    /// Reconciles the local HTTP API server with `cfg.settings`.
    /// Stops any existing listener cleanly, then binds the new address if enabled.
    pub async fn apply_settings(
        &self,
        service: AppService,
        cfg: &AppConfig,
    ) -> Result<LocalApiStatus, String> {
        let _guard = self.lifecycle_lock.lock().await;
        self.stop_unlocked().await;

        let port = cfg.settings.local_api_port;
        let allow_lan = cfg.settings.local_api_allow_lan;
        let host = if allow_lan { "0.0.0.0" } else { "127.0.0.1" };
        let addr_str = format!("{}:{}", host, port);

        if !cfg.settings.local_api_enabled {
            let mut rt = self.inner.lock().await;
            rt.running = false;
            rt.bind_addr = addr_str;
            rt.port = port;
            rt.allow_lan = allow_lan;
            rt.last_error = None;
            return Ok(LocalApiStatus {
                enabled: false,
                running: false,
                bind_addr: rt.bind_addr.clone(),
                port,
                allow_lan,
                last_error: None,
            });
        }

        let sock_addr: SocketAddr = addr_str
            .parse()
            .map_err(|e| format!("无效的本地 API 监听地址 {}: {}", addr_str, e))?;

        let listener = match tokio::net::TcpListener::bind(sock_addr).await {
            Ok(l) => l,
            Err(e) => {
                let msg = format!("启动本地控制 API 失败（{} 被占用或无权限）：{}", addr_str, e);
                let mut rt = self.inner.lock().await;
                rt.running = false;
                rt.bind_addr = addr_str;
                rt.port = port;
                rt.allow_lan = allow_lan;
                rt.last_error = Some(msg.clone());
                return Err(msg);
            }
        };

        let api_state = LocalApiState {
            service: service.clone(),
            bind_port: port,
        };
        let router = build_router(api_state);
        let (tx, rx) = oneshot::channel::<()>();

        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = rx.await;
                })
                .await;
        });

        service
            .core
            .push_log(
                "info",
                format!(
                    "桌面端本地控制 API 已启动：http://{}（需 Bearer Token 鉴权）",
                    addr_str
                ),
            )
            .await;

        let mut rt = self.inner.lock().await;
        rt.running = true;
        rt.bind_addr = addr_str.clone();
        rt.port = port;
        rt.allow_lan = allow_lan;
        rt.last_error = None;
        rt.shutdown_tx = Some(tx);
        rt.task = Some(task);

        Ok(LocalApiStatus {
            enabled: true,
            running: true,
            bind_addr: addr_str,
            port,
            allow_lan,
            last_error: None,
        })
    }
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let max_len = ab.len().max(bb.len());
    let mut diff = ab.len() ^ bb.len();
    for i in 0..max_len {
        let x = *ab.get(i).unwrap_or(&0);
        let y = *bb.get(i).unwrap_or(&0);
        diff |= (x ^ y) as usize;
    }
    diff == 0
}

fn extract_bearer(req: &Request) -> Option<String> {
    req.headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn is_loopback_host_header(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    if h.is_empty() {
        return false;
    }
    // IPv6 bracket form: [::1] or [::1]:<u16>
    if let Some(rest) = h.strip_prefix('[') {
        let Some((addr, after)) = rest.split_once(']') else {
            return false;
        };
        if addr != "::1" {
            return false;
        }
        if after.is_empty() {
            return true;
        }
        return after
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .is_some();
    }
    if let Some((host_only, port_str)) = h.split_once(':') {
        matches!(host_only, "127.0.0.1" | "localhost") && port_str.parse::<u16>().is_ok()
    } else {
        matches!(h.as_str(), "127.0.0.1" | "localhost")
    }
}

async fn security_middleware(
    State(state): State<LocalApiState>,
    req: Request,
    next: Next,
) -> Response {
    let cfg = state.service.config_clone().await;

    // 1. Block browser cross-site / browser-origin requests (CSRF mitigation)
    if let Some(sfs) = req
        .headers()
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
    {
        if sfs.eq_ignore_ascii_case("cross-site") {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "拒绝跨站浏览器请求 (cross-site)" })),
            )
                .into_response();
        }
    }
    if req.headers().contains_key(header::ORIGIN) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "桌面端本地控制 API 不允许来自浏览器的跨域 Origin 调用" })),
        )
            .into_response();
    }

    // 2. DNS-rebinding guard when bound strictly to loopback (also rejects missing/non-ASCII Host)
    if !cfg.settings.local_api_allow_lan {
        let host_ok = req
            .headers()
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .map(is_loopback_host_header)
            .unwrap_or(false);
        if !host_ok {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "仅允许本机回环地址访问（已拦截异常或缺失的 Host 头）" })),
            )
                .into_response();
        }
    }

    // 3. Mandatory Bearer Token auth (constant-time comparison against live token)
    let expected = cfg.settings.local_api_token.trim();
    if expected.is_empty() {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "本地控制 API 令牌未初始化" })),
        )
            .into_response();
    }
    let Some(provided) = extract_bearer(&req) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "缺少认证头：请携带 Authorization: Bearer <localApiToken>" })),
        )
            .into_response();
    };
    if !constant_time_eq(&provided, expected) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "无效的本地控制 API Bearer Token" })),
        )
            .into_response();
    }

    next.run(req).await
}

type ApiResult<T> = Result<Json<T>, (StatusCode, Json<Value>)>;

fn api_err(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": msg.into() })))
}

fn from_service_err(err: ServiceError) -> (StatusCode, Json<Value>) {
    match err {
        ServiceError::BadRequest(m) => api_err(StatusCode::BAD_REQUEST, m),
        ServiceError::NotFound(m) => api_err(StatusCode::NOT_FOUND, m),
        ServiceError::BadGateway(m) => api_err(StatusCode::BAD_GATEWAY, m),
        ServiceError::Internal(m) => api_err(StatusCode::INTERNAL_SERVER_ERROR, m),
    }
}

async fn redacted_snapshot(state: &LocalApiState) -> AppStateSnapshot {
    let bin = MihomoManager::find_binary();
    let tun_perm = sysproxy::check_tun_permission(bin.as_deref());
    let mut snap = state.service.snapshot(tun_perm).await;
    snap.config = snap.config.redacted_for_external_api();
    snap
}

// ---------- Handlers ----------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HealthResp {
    ok: bool,
    app: &'static str,
    version: &'static str,
}

async fn get_health() -> Json<HealthResp> {
    Json(HealthResp {
        ok: true,
        app: "mio",
        version: env!("CARGO_PKG_VERSION"),
    })
}

#[derive(Deserialize)]
struct AiGuideQuery {
    #[serde(default)]
    section: Option<String>,
}

async fn get_ai_guide(
    State(state): State<LocalApiState>,
    Query(q): Query<AiGuideQuery>,
) -> impl IntoResponse {
    let base = format!("http://127.0.0.1:{}/api", state.bind_port);
    let md = state
        .service
        .render_ai_guide(base, false, q.section.as_deref())
        .await;
    (
        [
            (header::CONTENT_TYPE, "text/markdown; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        md,
    )
}

async fn get_state(State(state): State<LocalApiState>) -> ApiResult<AppStateSnapshot> {
    Ok(Json(redacted_snapshot(&state).await))
}

async fn start_core(State(state): State<LocalApiState>) -> ApiResult<AppStateSnapshot> {
    let cfg = state.service.config_clone().await;
    state
        .service
        .core
        .start(&cfg)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if cfg.settings.system_proxy {
        let _ = sysproxy::apply_system_proxy(
            true,
            cfg.settings.mixed_port,
            &cfg.settings.bypass_domains,
        );
    }
    Ok(Json(redacted_snapshot(&state).await))
}

async fn stop_core(State(state): State<LocalApiState>) -> ApiResult<AppStateSnapshot> {
    let cfg = state.service.config_clone().await;
    if cfg.settings.system_proxy {
        let _ = sysproxy::apply_system_proxy(false, cfg.settings.mixed_port, &[]);
    }
    state
        .service
        .core
        .stop()
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn restart_core(State(state): State<LocalApiState>) -> ApiResult<AppStateSnapshot> {
    let cfg = state.service.config_clone().await;
    state
        .service
        .core
        .restart(&cfg)
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn clear_cache(State(state): State<LocalApiState>) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .clear_cache_core()
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

#[derive(Deserialize)]
struct ModeReq {
    mode: String,
}

async fn set_mode(
    State(state): State<LocalApiState>,
    Json(req): Json<ModeReq>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .set_mode(&req.mode)
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

#[derive(Deserialize)]
struct EnableReq {
    #[serde(alias = "enable")]
    enabled: bool,
}

async fn toggle_system_proxy(
    State(state): State<LocalApiState>,
    Json(req): Json<EnableReq>,
) -> ApiResult<AppStateSnapshot> {
    let (prev_enabled, mixed_port, bypass) = {
        let cfg = state.service.config_clone().await;
        (
            cfg.settings.system_proxy,
            cfg.settings.mixed_port,
            cfg.settings.bypass_domains,
        )
    };
    sysproxy::apply_system_proxy(req.enabled, mixed_port, &bypass)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    {
        let mut guard = state.service.config.lock().await;
        guard.settings.system_proxy = req.enabled;
        if let Err(e) = kaze_core::store::save_config(&guard) {
            guard.settings.system_proxy = prev_enabled;
            let _ = sysproxy::apply_system_proxy(prev_enabled, mixed_port, &bypass);
            return Err(api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
        }
    }
    Ok(Json(redacted_snapshot(&state).await))
}

async fn toggle_tun(
    State(state): State<LocalApiState>,
    Json(req): Json<EnableReq>,
) -> ApiResult<AppStateSnapshot> {
    if req.enabled {
        let bin = MihomoManager::find_binary();
        let perm = sysproxy::check_tun_permission(bin.as_deref());
        if !perm.ready {
            return Err(api_err(
                StatusCode::PRECONDITION_FAILED,
                format!(
                    "当前尚未完成 TUN 权限授权，无法通过本地 API 直接弹窗提权（请先在桌面客户端 UI 授权）：{}",
                    perm.message
                ),
            ));
        }
    }
    let cfg = {
        let mut guard = state.service.config.lock().await;
        guard.settings.enable_tun = req.enabled;
        kaze_core::store::save_config(&guard)
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        guard.clone()
    };
    let (running, _) = state.service.core.is_running().await;
    if running {
        if let Err(err) = state.service.core.restart(&cfg).await {
            let rollback = {
                let mut guard = state.service.config.lock().await;
                guard.settings.enable_tun = !req.enabled;
                let _ = kaze_core::store::save_config(&guard);
                guard.clone()
            };
            let _ = state.service.core.start(&rollback).await;
            return Err(api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("切换 TUN 失败，已自动回滚: {}", err),
            ));
        }
    } else {
        let _ = config_gen::write_mihomo_config(&cfg);
    }
    Ok(Json(redacted_snapshot(&state).await))
}

#[derive(Deserialize)]
struct ImportUrlReq {
    url: String,
    name: Option<String>,
}

async fn import_url_subscription(
    State(state): State<LocalApiState>,
    Json(req): Json<ImportUrlReq>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .import_url_subscription(&req.url, req.name)
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn save_subscription(
    State(state): State<LocalApiState>,
    Json(sub): Json<Subscription>,
) -> ApiResult<AppStateSnapshot> {
    // Security: never allow external API to copy arbitrary host paths
    state
        .service
        .save_subscription(sub, false)
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadSubReq {
    id: String,
    name: String,
    filename: String,
    content: String,
    role: String,
    prefix: String,
    enable_now: bool,
}

async fn save_uploaded_subscription(
    State(state): State<LocalApiState>,
    Json(req): Json<UploadSubReq>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .save_uploaded_subscription(
            req.id,
            req.name,
            req.filename,
            req.content,
            req.role,
            req.prefix,
            req.enable_now,
        )
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn get_subscription_yaml(
    State(state): State<LocalApiState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<SubscriptionYamlPayload> {
    let payload = state
        .service
        .get_subscription_yaml(&id)
        .await
        .map_err(from_service_err)?;
    Ok(Json(payload))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveYamlReq {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    interval: Option<u64>,
    #[serde(alias = "content")]
    yaml_content: String,
}

async fn save_subscription_yaml(
    State(state): State<LocalApiState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<SaveYamlReq>,
) -> ApiResult<AppStateSnapshot> {
    let existing = {
        let cfg = state.service.config_clone().await;
        cfg.subscriptions.into_iter().find(|s| s.id == id)
    };
    let name = req
        .name
        .filter(|s| !s.trim().is_empty())
        .or_else(|| existing.as_ref().map(|s| s.name.clone()))
        .unwrap_or_default();
    let url = req
        .url
        .or_else(|| existing.as_ref().map(|s| s.url.clone()))
        .unwrap_or_default();
    let interval = req
        .interval
        .or_else(|| existing.as_ref().map(|s| s.interval))
        .unwrap_or(86400);
    state
        .service
        .save_subscription_yaml(&id, &name, &url, interval, &req.yaml_content, false)
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn activate_single_subscription(
    State(state): State<LocalApiState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .activate_single_subscription(&id)
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn inspect_subscription_config(
    AxumPath(id): AxumPath<String>,
) -> ApiResult<SubscriptionInspection> {
    let info = AppService::inspect_subscription_config(&id).map_err(from_service_err)?;
    Ok(Json(info))
}

async fn delete_subscription(
    State(state): State<LocalApiState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .delete_subscription(&id)
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn toggle_subscription(
    State(state): State<LocalApiState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<EnableReq>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .toggle_subscription(&id, req.enabled)
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn refresh_subscription(
    State(state): State<LocalApiState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .refresh_single_http_subscription(&id)
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn refresh_providers(State(state): State<LocalApiState>) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .refresh_providers()
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn save_proxy_group(
    State(state): State<LocalApiState>,
    Json(group): Json<CustomProxyGroup>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .save_proxy_group(group)
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

#[derive(Deserialize)]
struct ReorderIdsReq {
    ids: Vec<String>,
}

async fn reorder_proxy_groups(
    State(state): State<LocalApiState>,
    Json(req): Json<ReorderIdsReq>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .reorder_proxy_groups(req.ids)
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReorderSingleSubReq {
    sub_id: String,
    names: Vec<String>,
}

async fn reorder_single_sub_groups(
    State(state): State<LocalApiState>,
    Json(req): Json<ReorderSingleSubReq>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .reorder_single_sub_groups(req.sub_id, req.names)
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn delete_proxy_group(
    State(state): State<LocalApiState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .delete_proxy_group(&id)
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn apply_builtin_ruleset(State(state): State<LocalApiState>) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .apply_builtin_ruleset()
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn get_rule_providers(
    State(state): State<LocalApiState>,
) -> ApiResult<Vec<RuleProviderItem>> {
    let items = state
        .service
        .get_rule_providers()
        .await
        .map_err(from_service_err)?;
    Ok(Json(items))
}

async fn update_rule_provider(
    State(state): State<LocalApiState>,
    AxumPath(name): AxumPath<String>,
) -> ApiResult<Vec<RuleProviderItem>> {
    let items = state
        .service
        .update_rule_provider(&name)
        .await
        .map_err(from_service_err)?;
    Ok(Json(items))
}

#[derive(Deserialize)]
struct RuleSetEntriesQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    offset: usize,
    #[serde(default = "default_page_limit")]
    limit: usize,
}

fn default_page_limit() -> usize {
    50
}

async fn query_ruleset_entries(
    State(state): State<LocalApiState>,
    AxumPath(name): AxumPath<String>,
    Query(q): Query<RuleSetEntriesQuery>,
) -> ApiResult<RuleSetEntriesPage> {
    let page = state
        .service
        .query_ruleset_entries(name, q.q, q.offset, q.limit.clamp(1, 200))
        .await
        .map_err(from_service_err)?;
    Ok(Json(page))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchRuleSetsQuery {
    #[serde(default)]
    q: String,
    #[serde(default = "default_per_set", alias = "limit_per_set")]
    limit_per_set: usize,
}

fn default_per_set() -> usize {
    5
}

async fn search_all_rulesets(
    State(state): State<LocalApiState>,
    Query(q): Query<SearchRuleSetsQuery>,
) -> ApiResult<Vec<RuleSetGlobalMatch>> {
    let res = state
        .service
        .search_all_rulesets(q.q, q.limit_per_set.clamp(1, 20))
        .await
        .map_err(from_service_err)?;
    Ok(Json(res))
}

async fn save_rule(
    State(state): State<LocalApiState>,
    Json(rule): Json<CustomRule>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .save_rule(rule)
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn toggle_rule(
    State(state): State<LocalApiState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<EnableReq>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .toggle_rule(&id, req.enabled)
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn delete_rule(
    State(state): State<LocalApiState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .delete_rule(&id)
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn get_proxies(State(state): State<LocalApiState>) -> ApiResult<ProxiesOverview> {
    let ov = state.service.get_proxies().await.map_err(from_service_err)?;
    Ok(Json(ov))
}

#[derive(Deserialize)]
struct SelectProxyReq {
    group: String,
    #[serde(alias = "name")]
    proxy: String,
}

async fn select_proxy(
    State(state): State<LocalApiState>,
    Json(req): Json<SelectProxyReq>,
) -> ApiResult<Value> {
    state
        .service
        .select_proxy(&req.group, &req.proxy)
        .await
        .map_err(from_service_err)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct GroupReq {
    group: String,
}

async fn test_group_delay(
    State(state): State<LocalApiState>,
    Json(req): Json<GroupReq>,
) -> ApiResult<HashMap<String, u64>> {
    let delays = state
        .service
        .test_group_delay(&req.group)
        .await
        .map_err(from_service_err)?;
    Ok(Json(delays))
}

#[derive(Deserialize)]
struct ProxyReq {
    #[serde(alias = "name")]
    proxy: String,
}

async fn test_proxy_delay(
    State(state): State<LocalApiState>,
    Json(req): Json<ProxyReq>,
) -> ApiResult<Value> {
    let delay = state
        .service
        .test_proxy_delay(&req.proxy)
        .await
        .map_err(from_service_err)?;
    Ok(Json(json!({ "delay": delay })))
}

async fn get_traffic(State(state): State<LocalApiState>) -> ApiResult<TrafficSnapshot> {
    Ok(Json(state.service.get_traffic().await))
}

#[derive(Deserialize)]
struct TrafficStatsQuery {
    #[serde(default)]
    days: Option<usize>,
}

async fn get_traffic_stats(
    State(state): State<LocalApiState>,
    Query(q): Query<TrafficStatsQuery>,
) -> ApiResult<TrafficStatsSnapshot> {
    Ok(Json(state.service.get_traffic_stats(q.days.unwrap_or(7)).await))
}

async fn clear_traffic_stats(State(state): State<LocalApiState>) -> ApiResult<Value> {
    state
        .service
        .clear_traffic_stats()
        .await
        .map_err(from_service_err)?;
    Ok(Json(json!({ "ok": true })))
}

async fn get_connections(State(state): State<LocalApiState>) -> ApiResult<ConnectionsSnapshot> {
    let c = state
        .service
        .get_connections()
        .await
        .map_err(from_service_err)?;
    Ok(Json(c))
}

async fn close_connection(
    State(state): State<LocalApiState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Value> {
    state
        .service
        .close_connection(&id)
        .await
        .map_err(from_service_err)?;
    Ok(Json(json!({ "ok": true })))
}

async fn close_all_connections(State(state): State<LocalApiState>) -> ApiResult<Value> {
    state
        .service
        .close_all_connections()
        .await
        .map_err(from_service_err)?;
    Ok(Json(json!({ "ok": true })))
}

async fn get_logs(State(state): State<LocalApiState>) -> ApiResult<Vec<LogEntry>> {
    Ok(Json(state.service.get_logs().await))
}

async fn clear_logs(State(state): State<LocalApiState>) -> ApiResult<Value> {
    state.service.clear_logs().await;
    Ok(Json(json!({ "ok": true })))
}

async fn get_generated_yaml(State(state): State<LocalApiState>) -> ApiResult<Value> {
    let yaml = state
        .service
        .get_generated_yaml()
        .await
        .map_err(from_service_err)?;
    Ok(Json(json!({ "yaml": yaml })))
}

#[derive(Deserialize)]
struct ParseUrisReq {
    #[serde(alias = "rawInput")]
    input: String,
}

async fn parse_node_uris_api(
    State(state): State<LocalApiState>,
    Json(req): Json<ParseUrisReq>,
) -> ApiResult<Vec<ParsedNodePreview>> {
    Ok(Json(state.service.parse_node_uris(&req.input)))
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SaveCustomNodeBody {
    Wrapped {
        node: CustomNode,
        #[serde(default, rename = "selectAfterSave")]
        select_after_save: bool,
    },
    Direct(CustomNode),
}

async fn save_custom_node_api(
    State(state): State<LocalApiState>,
    Json(body): Json<SaveCustomNodeBody>,
) -> ApiResult<AppStateSnapshot> {
    let (node, select_after_save) = match body {
        SaveCustomNodeBody::Wrapped {
            node,
            select_after_save,
        } => (node, select_after_save),
        SaveCustomNodeBody::Direct(node) => (node, false),
    };
    state
        .service
        .save_custom_node(node, select_after_save)
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn toggle_custom_node_api(
    State(state): State<LocalApiState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<EnableReq>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .toggle_custom_node(&id, req.enabled)
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn delete_custom_node_api(
    State(state): State<LocalApiState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .delete_custom_node(&id)
        .await
        .map_err(from_service_err)?;
    Ok(Json(redacted_snapshot(&state).await))
}

async fn test_route_api(
    State(state): State<LocalApiState>,
    Json(req): Json<RouteTestRequest>,
) -> ApiResult<RouteTestResult> {
    let res = state
        .service
        .test_route(req)
        .await
        .map_err(from_service_err)?;
    Ok(Json(res))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProbeNodeReq {
    node_name: String,
}

async fn probe_node_exit_api(
    State(state): State<LocalApiState>,
    Json(req): Json<ProbeNodeReq>,
) -> ApiResult<NodeExitProbeResult> {
    let res = state
        .service
        .probe_node_exit(&req.node_name)
        .await
        .map_err(from_service_err)?;
    Ok(Json(res))
}

async fn get_override_api(State(state): State<LocalApiState>) -> ApiResult<GlobalOverrideConfig> {
    Ok(Json(state.service.get_global_override().await))
}

async fn validate_override_api(
    State(state): State<LocalApiState>,
    Json(req): Json<GlobalOverrideConfig>,
) -> ApiResult<GlobalOverrideValidationResult> {
    let res = state
        .service
        .validate_global_override(req.yaml, req.enabled)
        .await;
    Ok(Json(res))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SaveOverrideResp {
    validation: GlobalOverrideValidationResult,
    state: AppStateSnapshot,
}

async fn save_override_api(
    State(state): State<LocalApiState>,
    Json(req): Json<GlobalOverrideConfig>,
) -> ApiResult<SaveOverrideResp> {
    let validation = state
        .service
        .save_global_override(req.yaml, req.enabled)
        .await
        .map_err(from_service_err)?;
    let snap = redacted_snapshot(&state).await;
    Ok(Json(SaveOverrideResp {
        validation,
        state: snap,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportBackupReq {
    #[serde(default)]
    scopes: BackupScopes,
    #[serde(default)]
    passphrase: Option<String>,
}

async fn export_backup_api(
    State(state): State<LocalApiState>,
    Json(req): Json<ExportBackupReq>,
) -> ApiResult<BackupExportResult> {
    let res = state
        .service
        .export_backup(req.scopes, req.passphrase)
        .await
        .map_err(from_service_err)?;
    Ok(Json(res))
}

async fn post_mcp(
    State(state): State<LocalApiState>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let payload: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => {
            return (
                StatusCode::OK,
                [
                    (header::CACHE_CONTROL, "no-store"),
                    (
                        header::HeaderName::from_static("mcp-protocol-version"),
                        kaze_core::mcp::MCP_PROTOCOL_LATEST,
                    ),
                ],
                Json(kaze_core::mcp::jsonrpc_parse_error()),
            )
                .into_response();
        }
    };

    let tun_permission = if kaze_core::mcp::mcp_payload_needs_tun_permission(&payload) {
        tokio::task::spawn_blocking(|| {
            let bin = MihomoManager::find_binary();
            sysproxy::check_tun_permission(bin.as_deref())
        })
        .await
        .unwrap_or_else(|_| kaze_core::models::TunPermissionInfo {
            ready: false,
            platform: std::env::consts::OS.to_string(),
            message: String::new(),
            hint_command: None,
        })
    } else {
        kaze_core::models::TunPermissionInfo {
            ready: false,
            platform: std::env::consts::OS.to_string(),
            message: String::new(),
            hint_command: None,
        }
    };

    let allow_lan = state
        .service
        .config_clone()
        .await
        .settings
        .local_api_allow_lan;
    let host_part = if allow_lan {
        headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim())
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 128
                    && s.chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '[' | ']'))
            })
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("127.0.0.1:{}", state.bind_port))
    } else {
        format!("127.0.0.1:{}", state.bind_port)
    };

    let runtime = McpRuntimeInfo {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        api_base_url: format!("http://{}/api", host_part),
        is_openwrt: false,
        tun_permission,
    };
    let mcp_headers = [
        (header::CACHE_CONTROL, "no-store"),
        (
            header::HeaderName::from_static("mcp-protocol-version"),
            kaze_core::mcp::MCP_PROTOCOL_LATEST,
        ),
    ];
    match handle_mcp_request(&state.service, &runtime, payload).await {
        Some(resp) => (StatusCode::OK, mcp_headers, Json(resp)).into_response(),
        None => (StatusCode::ACCEPTED, mcp_headers).into_response(),
    }
}

fn build_router(state: LocalApiState) -> Router {
    let protected = Router::new()
        .route("/ai-guide", get(get_ai_guide))
        .route("/state", get(get_state))
        .route("/core/start", post(start_core))
        .route("/core/stop", post(stop_core))
        .route("/core/restart", post(restart_core))
        .route("/core/clear-cache", post(clear_cache))
        .route("/mode", post(set_mode))
        .route("/system-proxy", post(toggle_system_proxy))
        .route("/tun", post(toggle_tun))
        .route("/subscriptions/import-url", post(import_url_subscription))
        .route("/subscriptions/save", post(save_subscription))
        .route("/subscriptions/upload", post(save_uploaded_subscription))
        .route("/subscriptions/{id}/yaml", get(get_subscription_yaml))
        .route("/subscriptions/{id}/yaml", put(save_subscription_yaml))
        .route(
            "/subscriptions/{id}/activate",
            post(activate_single_subscription),
        )
        .route(
            "/subscriptions/{id}/inspect",
            get(inspect_subscription_config),
        )
        .route("/subscriptions/{id}", delete(delete_subscription))
        .route("/subscriptions/{id}/toggle", post(toggle_subscription))
        .route("/subscriptions/{id}/refresh", post(refresh_subscription))
        .route("/providers/refresh", post(refresh_providers))
        .route("/proxy-groups/save", post(save_proxy_group))
        .route("/proxy-groups/reorder", post(reorder_proxy_groups))
        .route(
            "/proxy-groups/reorder-single",
            post(reorder_single_sub_groups),
        )
        .route("/proxy-groups/{id}", delete(delete_proxy_group))
        .route("/rules/apply-builtin", post(apply_builtin_ruleset))
        .route("/rule-providers", get(get_rule_providers))
        .route("/rule-providers/search", get(search_all_rulesets))
        .route("/rule-providers/{name}/update", post(update_rule_provider))
        .route("/rule-providers/{name}/entries", get(query_ruleset_entries))
        .route("/rules/save", post(save_rule))
        .route("/rules/{id}/toggle", post(toggle_rule))
        .route("/rules/{id}", delete(delete_rule))
        .route("/proxies", get(get_proxies))
        .route("/proxies/select", post(select_proxy))
        .route("/proxies/test-group", post(test_group_delay))
        .route("/proxies/test-node", post(test_proxy_delay))
        .route("/traffic", get(get_traffic))
        .route("/traffic-stats", get(get_traffic_stats))
        .route("/traffic-stats", delete(clear_traffic_stats))
        .route("/connections", get(get_connections))
        .route("/connections/{id}", delete(close_connection))
        .route("/connections", delete(close_all_connections))
        .route("/logs", get(get_logs))
        .route("/logs", delete(clear_logs))
        .route("/generated-yaml", get(get_generated_yaml))
        .route("/custom-nodes/parse", post(parse_node_uris_api))
        .route("/custom-nodes", post(save_custom_node_api))
        .route("/custom-nodes/{id}/toggle", post(toggle_custom_node_api))
        .route("/custom-nodes/{id}", delete(delete_custom_node_api))
        .route("/diagnostics/route-test", post(test_route_api))
        .route("/diagnostics/probe-node", post(probe_node_exit_api))
        .route("/override", get(get_override_api))
        .route("/override/validate", post(validate_override_api))
        .route("/override", put(save_override_api))
        .route("/sync/export", post(export_backup_api))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            security_middleware,
        ));

    let public = Router::new().route("/health", get(get_health));

    let mcp_router = Router::new()
        .route("/mcp", post(post_mcp))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            security_middleware,
        ));

    Router::new()
        .nest("/api", public.merge(protected))
        .merge(mcp_router)
        .layer(RequestBodyLimitLayer::new(MAX_BODY_BYTES))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn local_api_enforces_auth_csrf_dns_rebinding_redaction_and_md_guide() {
        let mut cfg = AppConfig::default();
        cfg.settings.local_api_enabled = true;
        cfg.settings.local_api_token = "mio-test-secret-token-123".to_string();
        cfg.settings.local_api_allow_lan = false;
        cfg.webdav.password = "super-secret-dav-pass".to_string();
        cfg.proxy_groups = kaze_core::models::default_proxy_groups();

        let service = AppService::new(
            Arc::new(Mutex::new(cfg)),
            Arc::new(MihomoManager::new()),
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = build_router(LocalApiState {
            service,
            bind_port: addr.port(),
        });

        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let base = format!("http://127.0.0.1:{}", addr.port());

        // 1. /api/health works without auth
        let health = client.get(format!("{}/api/health", base)).send().await.unwrap();
        assert_eq!(health.status(), 200);

        // 2. /api/state without auth -> 401
        let unauth = client.get(format!("{}/api/state", base)).send().await.unwrap();
        assert_eq!(unauth.status(), 401);

        // 3. /api/state with wrong token -> 401
        let bad_tok = client
            .get(format!("{}/api/state", base))
            .header("Authorization", "Bearer wrong-token")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_tok.status(), 401);

        // 4. Cross-site CSRF header -> 403
        let csrf = client
            .get(format!("{}/api/state", base))
            .header("Authorization", "Bearer mio-test-secret-token-123")
            .header("Sec-Fetch-Site", "cross-site")
            .send()
            .await
            .unwrap();
        assert_eq!(csrf.status(), 403);

        // 5. DNS rebinding foreign Host header -> 403
        let rebind = client
            .get(format!("{}/api/state", base))
            .header("Authorization", "Bearer mio-test-secret-token-123")
            .header("Host", "evil.example.com:19198")
            .send()
            .await
            .unwrap();
        assert_eq!(rebind.status(), 403);

        // 6. Valid token -> 200 + masks webdav.password & localApiToken
        let ok_state = client
            .get(format!("{}/api/state", base))
            .header("Authorization", "Bearer mio-test-secret-token-123")
            .send()
            .await
            .unwrap();
        assert_eq!(ok_state.status(), 200);
        let body: Value = ok_state.json().await.unwrap();
        assert_eq!(body["config"]["webdav"]["password"], "********");
        assert_eq!(body["config"]["settings"]["localApiToken"], "********");

        // 7. /api/ai-guide returns Markdown with live port & groups
        let guide = client
            .get(format!("{}/api/ai-guide", base))
            .header("Authorization", "Bearer mio-test-secret-token-123")
            .send()
            .await
            .unwrap();
        assert_eq!(guide.status(), 200);
        assert!(guide
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("text/markdown"));
        let md = guide.text().await.unwrap();
        assert!(md.contains(&format!("http://127.0.0.1:{}/api", addr.port())));
        assert!(md.contains("Proxy 节点选择"));
        assert!(md.contains("prepend-rules"));

        // 8. /api/ai-guide?section=yaml returns focused YAML tutorial Markdown
        let yaml_md = client
            .get(format!("{}/api/ai-guide?section=yaml", base))
            .header("Authorization", "Bearer mio-test-secret-token-123")
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(yaml_md.contains("Mio YAML 全局覆写编写教程"));
        assert!(!yaml_md.contains("Mihomo External Controller"));

        // 9. POST /mcp requires auth & serves MCP initialize + resources/read
        let mcp_unauth = client
            .post(format!("{}/mcp", base))
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}))
            .send()
            .await
            .unwrap();
        assert_eq!(mcp_unauth.status(), 401);

        let mcp_init = client
            .post(format!("{}/mcp", base))
            .header("Authorization", "Bearer mio-test-secret-token-123")
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}))
            .send()
            .await
            .unwrap();
        assert_eq!(mcp_init.status(), 200);
        let mcp_body: Value = mcp_init.json().await.unwrap();
        assert_eq!(mcp_body["result"]["serverInfo"]["name"], "mio");

        server.abort();
    }
}
