mod devices;
mod transparent;
mod upgrade;

use axum::extract::{Path as AxumPath, Query, Request, State};
use axum::http::{header, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use kaze_core::mihomo::MihomoManager;
use kaze_core::models::{
    AppConfig, AppSettings, AppStateSnapshot, AppUpdateInfo, BackupExportResult,
    BackupInspectResult, BackupScopes, ConnectionsSnapshot, CoreUpdateInfo, CoreUpgradeResult,
    CustomNode, CustomProxyGroup, CustomRule, DevicePolicy, GlobalOverrideConfig,
    GlobalOverrideValidationResult, LanDeviceItem, LogEntry, NodeExitProbeResult,
    OpenWrtUpgradeResult, ParsedNodePreview, ProxiesOverview, RouteTestRequest, RouteTestResult,
    RuleProviderItem, Subscription, SubscriptionInspection, SubscriptionYamlPayload,
    TrafficSnapshot, TunPermissionInfo, WebDavSyncConfig, WebDavSyncResult, WebDavTestResult,
};
use kaze_core::mcp::{
    handle_mcp_request_with_bridge, BoxFuture, McpHostBridge, McpRuntimeInfo,
};
use kaze_core::service::{AppService, ServiceError};
use kaze_core::traffic_stats::TrafficStatsSnapshot;
use kaze_core::{config_gen, store, updater};
use rust_embed::Embed;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use tokio::sync::Mutex;
use tower_http::limit::RequestBodyLimitLayer;
use uuid::Uuid;

#[derive(Embed)]
#[folder = "../../dist/"]
struct WebAssets;

const MAX_SESSIONS: usize = 64;
const LOGIN_MAX_FAILURES: usize = 8;
const LOGIN_WINDOW_SECS: u64 = 60;

#[derive(Clone)]
struct ServerState {
    service: AppService,
    password: Arc<String>,
    sessions: Arc<Mutex<VecDeque<String>>>,
    failed_logins: Arc<Mutex<VecDeque<std::time::Instant>>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ApiError {
    error: String,
}

fn err_resp(status: StatusCode, msg: impl Into<String>) -> (StatusCode, Json<ApiError>) {
    (status, Json(ApiError { error: msg.into() }))
}

fn svc_err(err: ServiceError) -> (StatusCode, Json<ApiError>) {
    match err {
        ServiceError::BadRequest(m) => err_resp(StatusCode::BAD_REQUEST, m),
        ServiceError::NotFound(m) => err_resp(StatusCode::NOT_FOUND, m),
        ServiceError::BadGateway(m) => err_resp(StatusCode::BAD_GATEWAY, m),
        ServiceError::Internal(m) => err_resp(StatusCode::INTERNAL_SERVER_ERROR, m),
    }
}

type ApiResult<T> = Result<Json<T>, (StatusCode, Json<ApiError>)>;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RuntimeInfo {
    runtime: &'static str,
    version: &'static str,
    arch: &'static str,
    auth_required: bool,
    authenticated: bool,
    has_core: bool,
    tun_ready: bool,
}

fn is_effective_root() -> bool {
    #[cfg(target_os = "linux")]
    {
        if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("Uid:") {
                    if let Some(euid) = rest.split_whitespace().nth(1) {
                        return euid == "0";
                    }
                }
            }
        }
        false
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

pub fn check_openwrt_tun_permission(binary: Option<&Path>) -> TunPermissionInfo {
    let tun_dev = Path::new("/dev/net/tun").exists();
    if !tun_dev {
        return TunPermissionInfo {
            ready: false,
            platform: "openwrt".to_string(),
            message: "未检测到 /dev/net/tun，请先在 OpenWrt 安装 kmod-tun 内核模块".to_string(),
            hint_command: Some("opkg update && opkg install kmod-tun".to_string()),
        };
    }
    if transparent::is_openwrt_router() && !transparent::has_fw4() {
        return TunPermissionInfo {
            ready: false,
            platform: "openwrt".to_string(),
            message: "未检测到 OpenWrt firewall4 (fw4)，透明代理需要 OpenWrt 22.03+（仍可使用局域网代理端口）".to_string(),
            hint_command: Some("opkg update && opkg install firewall4".to_string()),
        };
    }
    if transparent::is_openwrt_router() {
        let conflicts = transparent::detect_conflicting_proxies(&store::runtime_dir());
        if !conflicts.is_empty() {
            let (message, hint_command) = transparent::format_conflict_error(&conflicts);
            return TunPermissionInfo {
                ready: false,
                platform: "openwrt".to_string(),
                message,
                hint_command,
            };
        }
    }
    if is_effective_root() {
        let dns_port = transparent::active_dns_port();
        let message = if transparent::is_openwrt_router() && transparent::is_rules_installed() {
            format!(
                "OpenWrt 透明代理已生效（fw4 放行 {} 转发 + 局域网 DNS 53→:{}）",
                transparent::TUN_DEVICE_NAME,
                dns_port
            )
        } else {
            format!(
                "OpenWrt 透明代理已就绪（root + kmod-tun + fw4），开启后自动接管局域网流量与 DNS（53→:{}）",
                dns_port
            )
        };
        return TunPermissionInfo {
            ready: true,
            platform: "openwrt".to_string(),
            message,
            hint_command: None,
        };
    }
    if let Some(bin) = binary {
        if let Ok(out) = Command::new("getcap").arg(bin).output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                if text.contains("cap_net_admin") {
                    return TunPermissionInfo {
                        ready: true,
                        platform: "openwrt".to_string(),
                        message: "Mihomo 内核已具备 CAP_NET_ADMIN，TUN 模式就绪".to_string(),
                        hint_command: None,
                    };
                }
            }
        }
    }
    TunPermissionInfo {
        ready: false,
        platform: "openwrt".to_string(),
        message: "当前服务未以 root 运行且内核无 CAP_NET_ADMIN，无法创建 TUN 虚拟网卡".to_string(),
        hint_command: Some("/etc/init.d/kaze restart".to_string()),
    }
}

async fn sync_router_transparent(core: &MihomoManager, cfg: &AppConfig) -> anyhow::Result<()> {
    if cfg.settings.enable_tun {
        if let Some(msg) = transparent::apply(cfg)? {
            core.push_log("info", msg).await;
        }
    } else if transparent::teardown()? {
        core.push_log("info", "已关闭并清理 OpenWrt fw4 透明代理与 DNS 劫持规则")
            .await;
    }
    Ok(())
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

async fn is_token_valid(state: &ServerState, token: Option<&str>) -> bool {
    if state.password.is_empty() {
        return true;
    }
    let Some(t) = token else {
        return false;
    };
    let guard = state.sessions.lock().await;
    guard.iter().any(|s| constant_time_eq(s, t))
}

async fn auth_middleware(
    State(state): State<ServerState>,
    req: Request,
    next: Next,
) -> Response {
    if req.method() == Method::OPTIONS {
        return next.run(req).await;
    }
    if !matches!(*req.method(), Method::GET | Method::HEAD) {
        let has_client_hdr = req.headers().contains_key("x-mio-client");
        let is_json = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_ascii_lowercase().contains("application/json"))
            .unwrap_or(false);
        let is_cross_site = req
            .headers()
            .get("sec-fetch-site")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.eq_ignore_ascii_case("cross-site"))
            .unwrap_or(false);
        if is_cross_site || (!has_client_hdr && !is_json && state.password.is_empty()) {
            return err_resp(StatusCode::FORBIDDEN, "拒绝跨站或非法来源请求").into_response();
        }
    }
    if state.password.is_empty() {
        return next.run(req).await;
    }
    let token = extract_bearer(&req);
    if is_token_valid(&state, token.as_deref()).await {
        return next.run(req).await;
    }
    err_resp(StatusCode::UNAUTHORIZED, "需要登录访问密码").into_response()
}

async fn snapshot(state: &ServerState) -> AppStateSnapshot {
    let bin = MihomoManager::find_binary();
    let tun_perm = check_openwrt_tun_permission(bin.as_deref());
    let mut snap = state.service.snapshot(tun_perm).await;
    snap.config = snap.config.redacted_for_external_api();
    snap
}

// ---------- Public Auth & Runtime Endpoints ----------

async fn get_runtime(State(state): State<ServerState>, req: Request) -> Json<RuntimeInfo> {
    let token = extract_bearer(&req);
    let authenticated = is_token_valid(&state, token.as_deref()).await;
    let bin = MihomoManager::find_binary();
    let tun_ready = check_openwrt_tun_permission(bin.as_deref()).ready;
    Json(RuntimeInfo {
        runtime: "openwrt",
        version: env!("CARGO_PKG_VERSION"),
        arch: std::env::consts::ARCH,
        auth_required: !state.password.is_empty(),
        authenticated,
        has_core: bin.is_some(),
        tun_ready,
    })
}

#[derive(Deserialize)]
struct LoginReq {
    password: String,
}

#[derive(Serialize)]
struct LoginResp {
    token: String,
}

async fn post_login(
    State(state): State<ServerState>,
    Json(body): Json<LoginReq>,
) -> ApiResult<LoginResp> {
    if state.password.is_empty() {
        return Ok(Json(LoginResp {
            token: "openwrt-no-auth".to_string(),
        }));
    }
    let now = std::time::Instant::now();
    {
        let mut fails = state.failed_logins.lock().await;
        while fails
            .front()
            .map(|t| now.duration_since(*t).as_secs() >= LOGIN_WINDOW_SECS)
            .unwrap_or(false)
        {
            fails.pop_front();
        }
        if fails.len() >= LOGIN_MAX_FAILURES {
            return Err(err_resp(
                StatusCode::TOO_MANY_REQUESTS,
                "密码错误次数过多，请 1 分钟后再试",
            ));
        }
    }
    if !constant_time_eq(body.password.trim(), state.password.as_str()) {
        state.failed_logins.lock().await.push_back(now);
        return Err(err_resp(StatusCode::UNAUTHORIZED, "管理密码不正确"));
    }
    state.failed_logins.lock().await.clear();
    let token = format!(
        "kaze-{}{}",
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
    );
    let mut guard = state.sessions.lock().await;
    if guard.len() >= MAX_SESSIONS {
        guard.pop_front();
    }
    guard.push_back(token.clone());
    Ok(Json(LoginResp { token }))
}

async fn post_logout(State(state): State<ServerState>, req: Request) -> Json<serde_json::Value> {
    if let Some(tok) = extract_bearer(&req) {
        let mut guard = state.sessions.lock().await;
        guard.retain(|s| !constant_time_eq(s, &tok));
    }
    Json(serde_json::json!({ "ok": true }))
}

// ---------- Core, Transparent Proxy & Settings ----------

async fn get_state(State(state): State<ServerState>) -> ApiResult<AppStateSnapshot> {
    Ok(Json(snapshot(&state).await))
}

async fn start_core(State(state): State<ServerState>) -> ApiResult<AppStateSnapshot> {
    let cfg = state.service.config_clone().await;
    if cfg.settings.enable_tun {
        let bin = MihomoManager::find_binary();
        let perm = check_openwrt_tun_permission(bin.as_deref());
        if !perm.ready {
            return Err(err_resp(StatusCode::BAD_REQUEST, perm.message));
        }
    }
    state
        .service
        .core
        .start(&cfg)
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if let Err(e) = sync_router_transparent(&state.service.core, &cfg).await {
        let _ = transparent::teardown();
        if cfg.settings.enable_tun {
            let _ = state.service.core.stop().await;
        }
        state
            .service
            .core
            .push_log("error", format!("应用 OpenWrt 透明代理规则失败，已中止启动以防断网: {}", e))
            .await;
        return Err(err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
    }
    Ok(Json(snapshot(&state).await))
}

async fn stop_core(State(state): State<ServerState>) -> ApiResult<AppStateSnapshot> {
    if let Ok(true) = transparent::teardown() {
        state
            .service
            .core
            .push_log("info", "已清理 OpenWrt fw4 透明代理与 DNS 劫持规则")
            .await;
    }
    state
        .service
        .core
        .stop()
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(snapshot(&state).await))
}

async fn restart_core(State(state): State<ServerState>) -> ApiResult<AppStateSnapshot> {
    let cfg = state.service.config_clone().await;
    if cfg.settings.enable_tun {
        let bin = MihomoManager::find_binary();
        let perm = check_openwrt_tun_permission(bin.as_deref());
        if !perm.ready {
            return Err(err_resp(StatusCode::BAD_REQUEST, perm.message));
        }
    }
    if !cfg.settings.enable_tun {
        let _ = transparent::teardown();
    }
    state
        .service
        .core
        .restart(&cfg)
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if let Err(e) = sync_router_transparent(&state.service.core, &cfg).await {
        let _ = transparent::teardown();
        if cfg.settings.enable_tun {
            let _ = state.service.core.stop().await;
        }
        state
            .service
            .core
            .push_log("error", format!("重建 OpenWrt 透明代理规则失败，已中止内核以防断网: {}", e))
            .await;
        return Err(err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
    }
    Ok(Json(snapshot(&state).await))
}

async fn clear_cache(State(state): State<ServerState>) -> ApiResult<AppStateSnapshot> {
    let _ = transparent::teardown();
    let cfg = state.service.clear_cache_core().await.map_err(svc_err)?;
    if let Err(e) = sync_router_transparent(&state.service.core, &cfg).await {
        let _ = transparent::teardown();
        if cfg.settings.enable_tun {
            let _ = state.service.core.stop().await;
        }
        state
            .service
            .core
            .push_log("error", format!("清理缓存后重建透明代理规则失败: {}", e))
            .await;
        return Err(err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
    }
    Ok(Json(snapshot(&state).await))
}

#[derive(Deserialize)]
struct ModeReq {
    mode: String,
}

async fn set_mode(
    State(state): State<ServerState>,
    Json(req): Json<ModeReq>,
) -> ApiResult<AppStateSnapshot> {
    state.service.set_mode(&req.mode).await.map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

#[derive(Deserialize)]
struct EnableReq {
    #[serde(alias = "enabled")]
    enable: bool,
}

async fn toggle_tun(
    State(state): State<ServerState>,
    Json(req): Json<EnableReq>,
) -> ApiResult<AppStateSnapshot> {
    if req.enable {
        let bin = MihomoManager::find_binary();
        let perm = check_openwrt_tun_permission(bin.as_deref());
        if !perm.ready {
            return Err(err_resp(StatusCode::BAD_REQUEST, perm.message));
        }
    }

    let (prev_enabled, cfg) = {
        let mut guard = state.service.config.lock().await;
        let prev = guard.settings.enable_tun;
        guard.settings.enable_tun = req.enable;
        store::save_config(&guard)
            .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        (prev, guard.clone())
    };

    let (running, _) = state.service.core.is_running().await;
    if !req.enable {
        // Tear down DNS/fw4 hijack BEFORE stopping TUN so router DNS never stalls
        let _ = transparent::teardown();
    }
    if running {
        if let Err(err) = state.service.core.restart(&cfg).await {
            let rollback = {
                let mut guard = state.service.config.lock().await;
                guard.settings.enable_tun = prev_enabled;
                let _ = store::save_config(&guard);
                guard.clone()
            };
            let _ = state.service.core.start(&rollback).await;
            let _ = sync_router_transparent(&state.service.core, &rollback).await;
            return Err(err_resp(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("切换 TUN 失败，已自动回滚: {}", err),
            ));
        }
        if let Err(err) = sync_router_transparent(&state.service.core, &cfg).await {
            let rollback = {
                let mut guard = state.service.config.lock().await;
                guard.settings.enable_tun = prev_enabled;
                let _ = store::save_config(&guard);
                guard.clone()
            };
            let _ = transparent::teardown();
            let _ = state.service.core.restart(&rollback).await;
            let _ = sync_router_transparent(&state.service.core, &rollback).await;
            return Err(err_resp(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("配置 OpenWrt 透明代理失败，已自动回滚: {}", err),
            ));
        }
    } else {
        let _ = config_gen::write_mihomo_config(&cfg);
    }
    Ok(Json(snapshot(&state).await))
}

async fn update_settings(
    State(state): State<ServerState>,
    Json(settings): Json<AppSettings>,
) -> ApiResult<AppStateSnapshot> {
    if settings.enable_tun {
        let bin = MihomoManager::find_binary();
        let perm = check_openwrt_tun_permission(bin.as_deref());
        if !perm.ready {
            return Err(err_resp(StatusCode::BAD_REQUEST, perm.message));
        }
    }

    let was_tun = state.service.config_clone().await.settings.enable_tun;
    if was_tun && !settings.enable_tun {
        // Tear down DNS hijack before restarting core without TUN
        let _ = transparent::teardown();
    }

    let outcome = match state.service.update_settings_core(settings).await {
        Ok(o) => o,
        Err(err) => {
            let rolled = state.service.config_clone().await;
            let _ = sync_router_transparent(&state.service.core, &rolled).await;
            return Err(svc_err(err));
        }
    };

    if outcome.core_config_changed
        && outcome.running
        && (outcome.old.enable_tun != outcome.new_cfg.settings.enable_tun
            || (outcome.new_cfg.settings.enable_tun
                && (outcome.needs_restart || outcome.old.ipv6 != outcome.new_cfg.settings.ipv6)))
    {
        if let Err(e) = sync_router_transparent(&state.service.core, &outcome.new_cfg).await {
            state.service.rollback_config(outcome.prev_cfg.clone()).await;
            let _ = transparent::teardown();
            let _ = state.service.core.restart(&outcome.prev_cfg).await;
            let _ = sync_router_transparent(&state.service.core, &outcome.prev_cfg).await;
            return Err(err_resp(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("应用 OpenWrt 透明代理设置失败，已自动回滚: {}", e),
            ));
        }
    }

    Ok(Json(snapshot(&state).await))
}

// ---------- Subscriptions (delegated to AppService) ----------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportUrlReq {
    url: String,
    name: Option<String>,
    #[serde(default)]
    update_proxy: Option<String>,
}

async fn import_url_subscription(
    State(state): State<ServerState>,
    Json(req): Json<ImportUrlReq>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .import_url_subscription(&req.url, req.name, req.update_proxy)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

async fn save_subscription(
    State(state): State<ServerState>,
    Json(sub): Json<Subscription>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .save_subscription(sub, false)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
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
    State(state): State<ServerState>,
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
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

async fn get_subscription_yaml(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<SubscriptionYamlPayload> {
    state
        .service
        .get_subscription_yaml(&id)
        .await
        .map(Json)
        .map_err(svc_err)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveSubYamlReq {
    name: String,
    url: String,
    interval: u64,
    yaml_content: String,
    #[serde(default)]
    update_proxy: Option<String>,
}

async fn save_subscription_yaml(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<SaveSubYamlReq>,
) -> ApiResult<AppStateSnapshot> {
    let next_update_proxy = req.update_proxy.map(|raw| {
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    });
    state
        .service
        .save_subscription_yaml(
            &id,
            &req.name,
            &req.url,
            req.interval,
            &req.yaml_content,
            next_update_proxy,
            false,
        )
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetSubUpdateProxyReq {
    #[serde(default)]
    update_proxy: Option<String>,
}

async fn set_subscription_update_proxy(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<SetSubUpdateProxyReq>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .set_subscription_update_proxy(&id, req.update_proxy)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

async fn activate_single_subscription(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .activate_single_subscription(&id)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

async fn inspect_subscription_config(
    AxumPath(id): AxumPath<String>,
) -> ApiResult<SubscriptionInspection> {
    AppService::inspect_subscription_config(&id)
        .map(Json)
        .map_err(svc_err)
}

async fn delete_subscription(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .delete_subscription(&id)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

#[derive(Deserialize)]
struct ToggleReq {
    #[serde(alias = "enable")]
    enabled: bool,
}

async fn toggle_subscription(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<ToggleReq>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .toggle_subscription(&id, req.enabled)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

async fn refresh_subscription(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> ApiResult<AppStateSnapshot> {
    let update_proxy = if body.is_empty() {
        None
    } else {
        serde_json::from_slice::<SetSubUpdateProxyReq>(&body)
            .ok()
            .and_then(|r| r.update_proxy)
    };
    state
        .service
        .refresh_single_http_subscription(&id, update_proxy)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

async fn refresh_providers(State(state): State<ServerState>) -> ApiResult<usize> {
    state
        .service
        .refresh_providers()
        .await
        .map(Json)
        .map_err(svc_err)
}

// ---------- Proxy Groups & Rules ----------

async fn save_proxy_group(
    State(state): State<ServerState>,
    Json(group): Json<CustomProxyGroup>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .save_proxy_group(group)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

#[derive(Deserialize)]
struct ReorderIdsReq {
    ids: Vec<String>,
}

async fn reorder_proxy_groups(
    State(state): State<ServerState>,
    Json(req): Json<ReorderIdsReq>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .reorder_proxy_groups(req.ids)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReorderSingleReq {
    sub_id: String,
    names: Vec<String>,
}

async fn reorder_single_sub_groups(
    State(state): State<ServerState>,
    Json(req): Json<ReorderSingleReq>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .reorder_single_sub_groups(req.sub_id, req.names)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

async fn delete_proxy_group(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .delete_proxy_group(&id)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

async fn apply_builtin_ruleset(State(state): State<ServerState>) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .apply_builtin_ruleset()
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

async fn get_rule_providers(
    State(state): State<ServerState>,
) -> ApiResult<Vec<RuleProviderItem>> {
    state
        .service
        .get_rule_providers()
        .await
        .map(Json)
        .map_err(svc_err)
}

async fn update_rule_provider(
    State(state): State<ServerState>,
    AxumPath(name): AxumPath<String>,
) -> ApiResult<Vec<RuleProviderItem>> {
    state
        .service
        .update_rule_provider(&name)
        .await
        .map(Json)
        .map_err(svc_err)
}

async fn save_rule(
    State(state): State<ServerState>,
    Json(rule): Json<CustomRule>,
) -> ApiResult<AppStateSnapshot> {
    state.service.save_rule(rule).await.map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

async fn toggle_rule(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<ToggleReq>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .toggle_rule(&id, req.enabled)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

async fn delete_rule(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<AppStateSnapshot> {
    state.service.delete_rule(&id).await.map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

// ---------- OpenWrt LAN Devices & Device Policies ----------

async fn get_lan_devices(State(state): State<ServerState>) -> ApiResult<Vec<LanDeviceItem>> {
    let cfg = state.service.config_clone().await;
    let conns = state.service.core.get_connections(&cfg).await.unwrap_or_default();
    let list = tokio::task::spawn_blocking(move || devices::discover_lan_devices(&conns, &cfg))
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(list))
}

async fn save_device_policy(
    State(state): State<ServerState>,
    Json(policy): Json<DevicePolicy>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .save_device_policy(policy)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

async fn delete_device_policy(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .delete_device_policy(&id)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

// ---------- Proxies, Traffic, Connections, Logs ----------

async fn get_proxies(State(state): State<ServerState>) -> ApiResult<ProxiesOverview> {
    state.service.get_proxies().await.map(Json).map_err(svc_err)
}

#[derive(Deserialize)]
struct SelectProxyReq {
    group: String,
    #[serde(alias = "proxy")]
    name: String,
}

async fn select_proxy(
    State(state): State<ServerState>,
    Json(req): Json<SelectProxyReq>,
) -> ApiResult<serde_json::Value> {
    state
        .service
        .select_proxy(&req.group, &req.name)
        .await
        .map_err(svc_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
struct GroupReq {
    group: String,
}

async fn test_group_delay(
    State(state): State<ServerState>,
    Json(req): Json<GroupReq>,
) -> ApiResult<HashMap<String, u64>> {
    state
        .service
        .test_group_delay(&req.group)
        .await
        .map(Json)
        .map_err(svc_err)
}

#[derive(Deserialize)]
struct NameReq {
    #[serde(alias = "proxy")]
    name: String,
    #[serde(default)]
    batch: bool,
}

async fn test_proxy_delay(
    State(state): State<ServerState>,
    Json(req): Json<NameReq>,
) -> ApiResult<Option<u64>> {
    if req.batch {
        state.service.test_proxy_delay_batch(&req.name).await
    } else {
        state.service.test_proxy_delay(&req.name).await
    }
    .map(Json)
    .map_err(svc_err)
}

async fn get_traffic(State(state): State<ServerState>) -> Json<TrafficSnapshot> {
    Json(state.service.get_traffic().await)
}

#[derive(Deserialize)]
struct TrafficStatsQuery {
    end: Option<String>,
    #[serde(default)]
    days: Option<usize>,
}

async fn get_traffic_stats(
    State(state): State<ServerState>,
    Query(q): Query<TrafficStatsQuery>,
) -> Json<TrafficStatsSnapshot> {
    Json(state.service.core.traffic_range(q.days.unwrap_or(7), q.end.as_deref()).await)
}

async fn clear_traffic_stats(State(state): State<ServerState>) -> ApiResult<serde_json::Value> {
    state
        .service
        .clear_traffic_stats()
        .await
        .map_err(svc_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn get_connections(State(state): State<ServerState>) -> ApiResult<ConnectionsSnapshot> {
    state
        .service
        .get_connections()
        .await
        .map(Json)
        .map_err(svc_err)
}

async fn close_connection(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<serde_json::Value> {
    state.service.close_connection(&id).await.map_err(svc_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn close_all_connections(
    State(state): State<ServerState>,
) -> ApiResult<serde_json::Value> {
    state
        .service
        .close_all_connections()
        .await
        .map_err(svc_err)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn get_logs(State(state): State<ServerState>) -> Json<Vec<LogEntry>> {
    Json(state.service.get_logs().await)
}

// ---------- Custom / Chained Nodes, Diagnostics, Backup & WebDAV Sync, Self-Upgrade ----------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ParseUrisReq {
    #[serde(alias = "input")]
    raw_input: String,
}

async fn parse_node_uris_api(
    State(state): State<ServerState>,
    Json(req): Json<ParseUrisReq>,
) -> Json<Vec<ParsedNodePreview>> {
    Json(state.service.parse_node_uris(&req.raw_input))
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SaveCustomNodeReq {
    Wrapped {
        node: CustomNode,
        #[serde(default, rename = "selectAfterSave")]
        select_after_save: bool,
    },
    Direct(CustomNode),
}

async fn save_custom_node_api(
    State(state): State<ServerState>,
    Json(req): Json<SaveCustomNodeReq>,
) -> ApiResult<AppStateSnapshot> {
    let (node, select_after_save) = match req {
        SaveCustomNodeReq::Wrapped {
            node,
            select_after_save,
        } => (node, select_after_save),
        SaveCustomNodeReq::Direct(node) => (node, false),
    };
    state
        .service
        .save_custom_node(node, select_after_save)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

async fn toggle_custom_node_api(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<ToggleReq>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .toggle_custom_node(&id, req.enabled)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

async fn delete_custom_node_api(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .delete_custom_node(&id)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

async fn test_route_api(
    State(state): State<ServerState>,
    Json(req): Json<RouteTestRequest>,
) -> ApiResult<RouteTestResult> {
    state
        .service
        .test_route(req)
        .await
        .map(Json)
        .map_err(svc_err)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProbeNodeReq {
    node_name: String,
    #[serde(default)]
    specific: bool,
}

async fn node_details(State(state): State<ServerState>, Json(req): Json<NameReq>) -> Json<serde_json::Value> {
    let cfg = state.service.config_clone().await;
    Json(state.service.core.node_details(&cfg, &req.name).await)
}

async fn probe_outbound(State(state): State<ServerState>, Json(req): Json<ProbeNodeReq>) -> ApiResult<serde_json::Value> {
    let cfg = state.service.config_clone().await;
    kaze_core::diagnostics::probe_outbound(&cfg, &state.service.core, &req.node_name, req.specific)
        .await.map(Json).map_err(|e| err_resp(StatusCode::BAD_GATEWAY,e.to_string()))
}

async fn probe_node_exit_api(
    State(state): State<ServerState>,
    Json(req): Json<ProbeNodeReq>,
) -> ApiResult<NodeExitProbeResult> {
    state
        .service
        .probe_node_exit(&req.node_name)
        .await
        .map(Json)
        .map_err(svc_err)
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
    State(state): State<ServerState>,
    Json(req): Json<ExportBackupReq>,
) -> ApiResult<BackupExportResult> {
    state
        .service
        .export_backup(req.scopes, req.passphrase)
        .await
        .map(Json)
        .map_err(svc_err)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InspectBackupReq {
    raw_json: String,
    #[serde(default)]
    passphrase: Option<String>,
}

async fn inspect_backup_api(
    State(state): State<ServerState>,
    Json(req): Json<InspectBackupReq>,
) -> ApiResult<BackupInspectResult> {
    state
        .service
        .inspect_backup(&req.raw_json, req.passphrase)
        .await
        .map(Json)
        .map_err(svc_err)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportBackupReq {
    raw_json: String,
    #[serde(default)]
    passphrase: Option<String>,
    #[serde(default = "default_merge_mode")]
    mode: String,
    #[serde(default)]
    scopes: BackupScopes,
}

fn default_merge_mode() -> String {
    "merge".to_string()
}

async fn import_backup_api(
    State(state): State<ServerState>,
    Json(req): Json<ImportBackupReq>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .import_backup(&req.raw_json, req.passphrase, &req.mode, req.scopes)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

async fn save_webdav_config_api(
    State(state): State<ServerState>,
    Json(webdav): Json<WebDavSyncConfig>,
) -> ApiResult<AppStateSnapshot> {
    state
        .service
        .save_webdav_config(webdav)
        .await
        .map_err(svc_err)?;
    Ok(Json(snapshot(&state).await))
}

async fn test_webdav_api(
    State(state): State<ServerState>,
    Json(webdav): Json<WebDavSyncConfig>,
) -> ApiResult<WebDavTestResult> {
    state
        .service
        .test_webdav(webdav)
        .await
        .map(Json)
        .map_err(svc_err)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PushWebDavReq {
    webdav: WebDavSyncConfig,
    #[serde(default)]
    scopes: BackupScopes,
    #[serde(default)]
    passphrase: Option<String>,
}

async fn push_webdav_api(
    State(state): State<ServerState>,
    Json(req): Json<PushWebDavReq>,
) -> ApiResult<WebDavSyncResult> {
    state
        .service
        .push_webdav(req.webdav, req.scopes, req.passphrase)
        .await
        .map(Json)
        .map_err(svc_err)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullWebDavReq {
    webdav: WebDavSyncConfig,
    #[serde(default)]
    passphrase: Option<String>,
}

async fn pull_webdav_inspect_api(
    State(state): State<ServerState>,
    Json(req): Json<PullWebDavReq>,
) -> ApiResult<WebDavSyncResult> {
    state
        .service
        .pull_webdav_inspect(req.webdav, req.passphrase)
        .await
        .map(Json)
        .map_err(svc_err)
}

// ---------- Global YAML Override & Dynamic AI Guide ----------

async fn get_override_api(State(state): State<ServerState>) -> ApiResult<GlobalOverrideConfig> {
    Ok(Json(state.service.get_global_override().await))
}

async fn validate_override_api(
    State(state): State<ServerState>,
    Json(req): Json<GlobalOverrideConfig>,
) -> ApiResult<GlobalOverrideValidationResult> {
    Ok(Json(
        state
            .service
            .validate_global_override(req.yaml, req.enabled)
            .await,
    ))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SaveOverrideResp {
    validation: GlobalOverrideValidationResult,
    state: AppStateSnapshot,
}

async fn save_override_api(
    State(state): State<ServerState>,
    Json(req): Json<GlobalOverrideConfig>,
) -> ApiResult<SaveOverrideResp> {
    let validation = state
        .service
        .save_global_override(req.yaml, req.enabled)
        .await
        .map_err(svc_err)?;
    Ok(Json(SaveOverrideResp {
        validation,
        state: snapshot(&state).await,
    }))
}

#[derive(Deserialize)]
struct AiGuideQuery {
    #[serde(default)]
    section: Option<String>,
}

fn sanitize_host_header(headers: &axum::http::HeaderMap) -> Option<&str> {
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
}

/// Validates that the `Host` header targets a loopback, private LAN, CGNAT, link-local,
/// `.lan`/`.local`/`.home.arpa`, or single-label router hostname — rejecting public FQDNs
/// to defeat DNS Rebinding attacks against OpenWrt `POST /mcp`.
fn is_allowed_openwrt_mcp_host(raw_host: &str) -> bool {
    let h = raw_host.trim();
    if h.is_empty() || h.len() > 128 {
        return false;
    }
    let host_only = if let Some(rest) = h.strip_prefix('[') {
        match rest.split_once(']') {
            Some((ip6, after)) => {
                if after.is_empty()
                    || after
                        .strip_prefix(':')
                        .map(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
                        .unwrap_or(false)
                {
                    ip6
                } else {
                    return false;
                }
            }
            None => return false,
        }
    } else {
        match h.rsplit_once(':') {
            Some((left, port)) if !left.contains(':') && port.chars().all(|c| c.is_ascii_digit()) => {
                left
            }
            _ => h,
        }
    };
    let low = host_only.to_ascii_lowercase();
    if low == "localhost" {
        return true;
    }
    if let Ok(ip) = low.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v4) => {
                let [a, b, _, _] = v4.octets();
                v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || (a == 100 && (64..=127).contains(&b))
            }
            std::net::IpAddr::V6(v6) => {
                let seg0 = v6.segments()[0];
                v6.is_loopback()
                    || (seg0 & 0xfe00) == 0xfc00
                    || (seg0 & 0xffc0) == 0xfe80
            }
        };
    }
    if low.ends_with(".lan") || low.ends_with(".local") || low.ends_with(".home.arpa") {
        return true;
    }
    // Single-label local router hostname (e.g. "openwrt", "router", "kwrt")
    !low.contains('.')
        && low
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
}

async fn get_ai_guide_api(
    State(state): State<ServerState>,
    Query(q): Query<AiGuideQuery>,
    headers: axum::http::HeaderMap,
) -> impl IntoResponse {
    let host = sanitize_host_header(&headers).unwrap_or("<router-ip>:9098");
    let mcp_url = format!("http://{}/mcp", host);
    let md = state
        .service
        .render_ai_guide(mcp_url, true, q.section.as_deref())
        .await;
    (
        [
            (header::CONTENT_TYPE, "text/markdown; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        md,
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenWrtUpgradeReq {
    target_version: String,
    #[serde(default)]
    download_url: Option<String>,
}

async fn install_openwrt_app_update(
    State(state): State<ServerState>,
    Json(req): Json<OpenWrtUpgradeReq>,
) -> ApiResult<OpenWrtUpgradeResult> {
    let cfg = state.service.config_clone().await;
    let (running, _) = state.service.core.is_running().await;
    upgrade::perform_openwrt_self_upgrade(
        &cfg,
        running,
        &req.target_version,
        req.download_url.as_deref(),
    )
    .await
    .map(Json)
    .map_err(|e| err_resp(StatusCode::BAD_GATEWAY, e.to_string()))
}

async fn clear_logs(State(state): State<ServerState>) -> Json<serde_json::Value> {
    state.service.clear_logs().await;
    Json(serde_json::json!({ "ok": true }))
}

#[derive(Deserialize)]
struct RouterLogsQuery {
    #[serde(default)]
    scope: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RouterDiagnosticsLog {
    system_logs: Vec<LogEntry>,
    mem_total_kb: u64,
    mem_available_kb: u64,
    swap_total_kb: u64,
    swap_free_kb: u64,
    tun_iface_up: bool,
    fw4_rules_installed: bool,
    dns_port: u16,
    conflicts: Vec<String>,
    conflict_hint: Option<String>,
}

fn parse_proc_meminfo(raw: &str) -> (u64, u64, u64, u64) {
    let mut mem_total = 0u64;
    let mut mem_avail = 0u64;
    let mut mem_free = 0u64;
    let mut swap_total = 0u64;
    let mut swap_free = 0u64;
    for line in raw.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else { continue };
        let Some(val) = parts.next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        match key {
            "MemTotal:" => mem_total = val,
            "MemAvailable:" => mem_avail = val,
            "MemFree:" => mem_free = val,
            "SwapTotal:" => swap_total = val,
            "SwapFree:" => swap_free = val,
            _ => {}
        }
    }
    if mem_avail == 0 {
        mem_avail = mem_free;
    }
    (mem_total, mem_avail, swap_total, swap_free)
}

fn detect_sys_log_level(line: &str) -> &'static str {
    let l = line.to_ascii_lowercase();
    if l.contains(".err")
        || l.contains(".crit")
        || l.contains("out of memory")
        || l.contains("oom-kill")
        || l.contains("fatal")
        || l.contains("error")
        || l.contains("failed")
    {
        "error"
    } else if l.contains(".warn") || l.contains("warn") || l.contains("timeout") {
        "warn"
    } else {
        "info"
    }
}

fn parse_logread_lines(raw: &str, scope_all: bool) -> Vec<LogEntry> {
    let keywords = [
        "kaze",
        "mihomo",
        "mio ",
        "mio:",
        "/mio",
        "fw4",
        "nftables",
        "oom-kill",
        "out of memory",
        "openclash",
        "clash",
        "passwall",
        "homeproxy",
        "dnsmasq",
        "kaze-tun",
        "orphaned sockets",
    ];
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !scope_all {
            let lower = trimmed.to_ascii_lowercase();
            if !keywords.iter().any(|kw| lower.contains(kw)) {
                continue;
            }
        }
        // Extract HH:MM:SS timestamp from standard syslog/logread prefix if present
        let time = trimmed
            .split_whitespace()
            .find(|tok| {
                tok.len() == 8
                    && tok.as_bytes()[2] == b':'
                    && tok.as_bytes()[5] == b':'
                    && tok.bytes().enumerate().all(|(i, b)| i == 2 || i == 5 || b.is_ascii_digit())
            })
            .unwrap_or("--:--:--")
            .to_string();
        out.push(LogEntry {
            time,
            level: detect_sys_log_level(trimmed).to_string(),
            message: trimmed.to_string(),
        });
    }
    if out.len() > 250 {
        let skip = out.len() - 250;
        out.drain(0..skip);
    }
    out
}

async fn read_logread_with_timeout(scope_all: bool) -> Vec<LogEntry> {
    let bin = if Path::new("/sbin/logread").exists() {
        "/sbin/logread"
    } else if Path::new("/usr/sbin/logread").exists() {
        "/usr/sbin/logread"
    } else {
        "logread"
    };
    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(["-l", "300"]).kill_on_drop(true);
    match tokio::time::timeout(std::time::Duration::from_secs(3), cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout);
            parse_logread_lines(&text, scope_all)
        }
        _ => Vec::new(),
    }
}

async fn get_router_logs(
    Query(q): Query<RouterLogsQuery>,
) -> Json<RouterDiagnosticsLog> {
    let scope_all = q.scope.as_deref() == Some("all");
    let diag_fut = tokio::task::spawn_blocking(move || {
        let mem_raw = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let (mem_total_kb, mem_available_kb, swap_total_kb, swap_free_kb) =
            parse_proc_meminfo(&mem_raw);
        let tun_iface_up = Path::new("/sys/class/net")
            .join(transparent::TUN_DEVICE_NAME)
            .exists();
        let fw4_rules_installed = transparent::is_rules_installed();
        let dns_port = transparent::active_dns_port();

        let conflicts_raw = if transparent::is_openwrt_router() {
            transparent::detect_conflicting_proxies(&store::runtime_dir())
        } else {
            Vec::new()
        };
        let conflict_hint = conflicts_raw.first().map(|c| c.stop_hint.clone());
        let conflicts = conflicts_raw
            .into_iter()
            .map(|c| format!("{} (PID {})", c.name, c.pid))
            .collect();

        (
            mem_total_kb,
            mem_available_kb,
            swap_total_kb,
            swap_free_kb,
            tun_iface_up,
            fw4_rules_installed,
            dns_port,
            conflicts,
            conflict_hint,
        )
    });

    let (diag_res, system_logs) = tokio::join!(diag_fut, read_logread_with_timeout(scope_all));
    let (
        mem_total_kb,
        mem_available_kb,
        swap_total_kb,
        swap_free_kb,
        tun_iface_up,
        fw4_rules_installed,
        dns_port,
        conflicts,
        conflict_hint,
    ) = diag_res.unwrap_or((
        0,
        0,
        0,
        0,
        false,
        false,
        transparent::DEFAULT_DNS_PORT,
        Vec::new(),
        None,
    ));

    Json(RouterDiagnosticsLog {
        system_logs,
        mem_total_kb,
        mem_available_kb,
        swap_total_kb,
        swap_free_kb,
        tun_iface_up,
        fw4_rules_installed,
        dns_port,
        conflicts,
        conflict_hint,
    })
}

async fn get_generated_yaml(State(state): State<ServerState>) -> ApiResult<serde_json::Value> {
    let yaml = state.service.get_generated_yaml().await.map_err(svc_err)?;
    Ok(Json(serde_json::json!({ "yaml": yaml })))
}

// ---------- Updates ----------

async fn check_app_update(State(state): State<ServerState>) -> ApiResult<AppUpdateInfo> {
    state
        .service
        .check_app_update(Some("openwrt"))
        .await
        .map(Json)
        .map_err(svc_err)
}

async fn check_core_update(State(state): State<ServerState>) -> ApiResult<CoreUpdateInfo> {
    let bin = MihomoManager::find_binary();
    let tun_perm = check_openwrt_tun_permission(bin.as_deref());
    state
        .service
        .check_core_update(tun_perm)
        .await
        .map(Json)
        .map_err(svc_err)
}

async fn upgrade_mihomo_core(State(state): State<ServerState>) -> ApiResult<CoreUpgradeResult> {
    let (cfg, new_version, tun_needs_regrant) = state
        .service
        .upgrade_mihomo_core(|p| check_openwrt_tun_permission(Some(p)).ready, true)
        .await
        .map_err(svc_err)?;

    if tun_needs_regrant {
        let _ = transparent::teardown();
    } else if cfg.settings.enable_tun {
        if let Err(e) = sync_router_transparent(&state.service.core, &cfg).await {
            let _ = transparent::teardown();
            let _ = state.service.core.stop().await;
            state
                .service
                .core
                .push_log("error", format!("升级内核后应用透明代理规则失败，已中止内核以防断网: {}", e))
                .await;
            return Err(err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
        }
    }

    Ok(Json(CoreUpgradeResult {
        snapshot: snapshot(&state).await,
        new_version,
        tun_needs_regrant,
    }))
}

// ---------- Static Embedded SPA Handler ----------

async fn static_handler(req: Request) -> Response {
    let raw_path = req.uri().path().trim_start_matches('/');
    if raw_path.starts_with("api/") || raw_path == "api" || raw_path == "mcp" || raw_path.starts_with("mcp/") {
        return err_resp(StatusCode::NOT_FOUND, "API 路径不存在").into_response();
    }

    let candidate = if raw_path.is_empty() {
        "index.html"
    } else {
        raw_path
    };

    if let Some(asset) = WebAssets::get(candidate) {
        let mime = mime_guess::from_path(candidate).first_or_octet_stream();
        let cache = if candidate.starts_with("assets/") {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        return (
            [
                (header::CONTENT_TYPE, mime.as_ref().to_string()),
                (header::CACHE_CONTROL, cache.to_string()),
            ],
            asset.data.into_owned(),
        )
            .into_response();
    }

    if let Some(index) = WebAssets::get("index.html") {
        return (
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()),
                (header::CACHE_CONTROL, "no-cache".to_string()),
            ],
            index.data.into_owned(),
        )
            .into_response();
    }

    (StatusCode::NOT_FOUND, "Frontend dist assets missing").into_response()
}

fn build_router(state: ServerState) -> Router {
    let protected_api = Router::new()
        .route("/state", get(get_state))
        .route("/core/start", post(start_core))
        .route("/core/stop", post(stop_core))
        .route("/core/restart", post(restart_core))
        .route("/core/clear-cache", post(clear_cache))
        .route("/mode", post(set_mode))
        .route("/tun", post(toggle_tun))
        .route("/settings", post(update_settings))
        .route("/subscriptions/import-url", post(import_url_subscription))
        .route("/subscriptions/save", post(save_subscription))
        .route("/subscriptions/upload", post(save_uploaded_subscription))
        .route("/subscriptions/{id}/yaml", get(get_subscription_yaml))
        .route("/subscriptions/{id}/yaml", put(save_subscription_yaml))
        .route(
            "/subscriptions/{id}/update-proxy",
            put(set_subscription_update_proxy),
        )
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
        .route("/rule-providers/{name}/update", post(update_rule_provider))
        .route("/rules/save", post(save_rule))
        .route("/rules/{id}/toggle", post(toggle_rule))
        .route("/rules/{id}", delete(delete_rule))
        .route("/lan-devices", get(get_lan_devices))
        .route("/device-policies", post(save_device_policy))
        .route("/device-policies/{id}", delete(delete_device_policy))
        .route("/proxies", get(get_proxies))
        .route("/proxies/select", post(select_proxy))
        .route("/proxies/test-group", post(test_group_delay))
        .route("/proxies/test-node", post(test_proxy_delay))
        .route("/proxies/details", post(node_details))
        .route("/traffic", get(get_traffic))
        .route("/traffic-stats", get(get_traffic_stats))
        .route("/traffic-stats", delete(clear_traffic_stats))
        .route("/connections", get(get_connections))
        .route("/connections/{id}", delete(close_connection))
        .route("/connections", delete(close_all_connections))
        .route("/logs", get(get_logs))
        .route("/logs", delete(clear_logs))
        .route("/router-logs", get(get_router_logs))
        .route("/generated-yaml", get(get_generated_yaml))
        .route("/updates/app", get(check_app_update))
        .route("/updates/app/install", post(install_openwrt_app_update))
        .route("/updates/core", get(check_core_update))
        .route("/updates/core/upgrade", post(upgrade_mihomo_core))
        .route("/custom-nodes/parse", post(parse_node_uris_api))
        .route("/custom-nodes", post(save_custom_node_api))
        .route("/custom-nodes/{id}/toggle", post(toggle_custom_node_api))
        .route("/custom-nodes/{id}", delete(delete_custom_node_api))
        .route("/diagnostics/route-test", post(test_route_api))
        .route("/diagnostics/outbound", post(probe_outbound))
        .route("/diagnostics/probe-node", post(probe_node_exit_api))
        .route("/sync/export", post(export_backup_api))
        .route("/sync/inspect", post(inspect_backup_api))
        .route("/sync/import", post(import_backup_api))
        .route("/sync/webdav", put(save_webdav_config_api))
        .route("/sync/webdav/test", post(test_webdav_api))
        .route("/sync/webdav/push", post(push_webdav_api))
        .route("/sync/webdav/pull", post(pull_webdav_inspect_api))
        .route("/override", get(get_override_api))
        .route("/override/validate", post(validate_override_api))
        .route("/override", put(save_override_api))
        .route("/ai-guide", get(get_ai_guide_api))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ));

    let public_api = Router::new()
        .route("/runtime", get(get_runtime))
        .route("/auth/login", post(post_login))
        .route("/auth/logout", post(post_logout));

    let mcp_router = Router::new()
        .route("/mcp", post(post_mcp_api))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ));

    Router::new()
        .nest("/api", public_api.merge(protected_api))
        .merge(mcp_router)
        .fallback(static_handler)
        .layer(RequestBodyLimitLayer::new(16 * 1024 * 1024))
        .with_state(state)
}

struct OpenWrtMcpBridge {
    state: ServerState,
}

fn api_err_to_string(err: (StatusCode, Json<ApiError>)) -> String {
    if err.1.0.error.trim().is_empty() {
        format!("HTTP {}", err.0.as_u16())
    } else {
        err.1.0.error
    }
}

impl McpHostBridge for OpenWrtMcpBridge {
    fn start_core<'a>(&'a self) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            start_core(State(self.state.clone()))
                .await
                .map(|_| ())
                .map_err(api_err_to_string)
        })
    }

    fn stop_core<'a>(&'a self) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            stop_core(State(self.state.clone()))
                .await
                .map(|_| ())
                .map_err(api_err_to_string)
        })
    }

    fn restart_core<'a>(&'a self) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            restart_core(State(self.state.clone()))
                .await
                .map(|_| ())
                .map_err(api_err_to_string)
        })
    }

    fn clear_cache<'a>(&'a self) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            clear_cache(State(self.state.clone()))
                .await
                .map(|_| ())
                .map_err(api_err_to_string)
        })
    }

    fn toggle_system_proxy<'a>(&'a self, _enabled: bool) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move { Err("OpenWrt 使用透明代理，不支持桌面系统代理".to_string()) })
    }

    fn toggle_tun<'a>(&'a self, enabled: bool) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            toggle_tun(State(self.state.clone()), Json(EnableReq { enable: enabled }))
                .await
                .map(|_| ())
                .map_err(api_err_to_string)
        })
    }

    fn apply_updated_settings<'a>(
        &'a self,
        settings: AppSettings,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            update_settings(State(self.state.clone()), Json(settings))
                .await
                .map(|_| ())
                .map_err(api_err_to_string)
        })
    }

    fn get_lan_devices<'a>(&'a self) -> BoxFuture<'a, Result<serde_json::Value, String>> {
        Box::pin(async move {
            let Json(list) = get_lan_devices(State(self.state.clone()))
                .await
                .map_err(api_err_to_string)?;
            serde_json::to_value(list).map_err(|e| e.to_string())
        })
    }

    fn get_router_logs<'a>(
        &'a self,
        scope: Option<String>,
    ) -> BoxFuture<'a, Result<serde_json::Value, String>> {
        Box::pin(async move {
            let Json(diag) = get_router_logs(Query(RouterLogsQuery { scope })).await;
            serde_json::to_value(diag).map_err(|e| e.to_string())
        })
    }
}

async fn post_mcp_api(
    State(state): State<ServerState>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    // MCP Streamable HTTP (2025-03-26) security: reject browser Origin headers and DNS-rebinding public Host headers
    if headers.contains_key(header::ORIGIN) {
        return err_resp(StatusCode::FORBIDDEN, "MCP 端点禁止浏览器跨源请求").into_response();
    }
    let Some(host) = sanitize_host_header(&headers) else {
        return err_resp(StatusCode::FORBIDDEN, "拒绝非法或缺失的 Host 请求头").into_response();
    };
    if !is_allowed_openwrt_mcp_host(host) {
        return err_resp(
            StatusCode::FORBIDDEN,
            "拒绝非局域网地址或潜在 DNS Rebinding 的 Host 请求头",
        )
        .into_response();
    }

    let mcp_headers = [
        (header::CACHE_CONTROL, "no-store"),
        (
            header::HeaderName::from_static("mcp-protocol-version"),
            kaze_core::mcp::MCP_PROTOCOL_LATEST,
        ),
    ];

    let payload: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => {
            return (
                StatusCode::OK,
                mcp_headers,
                Json(kaze_core::mcp::jsonrpc_parse_error()),
            )
                .into_response();
        }
    };

    let tun_permission = if kaze_core::mcp::mcp_payload_needs_tun_permission(&payload) {
        tokio::task::spawn_blocking(|| {
            let bin = MihomoManager::find_binary();
            check_openwrt_tun_permission(bin.as_deref())
        })
        .await
        .unwrap_or_else(|_| kaze_core::models::TunPermissionInfo {
            ready: false,
            platform: "openwrt".to_string(),
            message: String::new(),
            hint_command: None,
        })
    } else {
        kaze_core::models::TunPermissionInfo {
            ready: false,
            platform: "openwrt".to_string(),
            message: String::new(),
            hint_command: None,
        }
    };

    let runtime = McpRuntimeInfo {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        mcp_endpoint_url: format!("http://{}/mcp", host),
        is_openwrt: true,
        tun_permission,
    };
    let bridge = OpenWrtMcpBridge {
        state: state.clone(),
    };
    match handle_mcp_request_with_bridge(&state.service, &runtime, &bridge, payload).await {
        Some(resp) => (StatusCode::OK, mcp_headers, Json(resp)).into_response(),
        None => (StatusCode::ACCEPTED, mcp_headers).into_response(),
    }
}

struct CliOpts {
    listen: String,
    data_dir: Option<String>,
    password: String,
    download_core: bool,
    cleanup_router: bool,
    no_auto_start: bool,
}

fn parse_cli_opts() -> CliOpts {
    let mut listen = std::env::var("KAZE_LISTEN").unwrap_or_else(|_| "0.0.0.0:9098".to_string());
    let mut data_dir = std::env::var("KAZE_DATA_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let mut password = std::env::var("KAZE_PASSWORD").unwrap_or_default();
    let mut download_core = false;
    let mut cleanup_router = false;
    let mut no_auto_start = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                println!("kaze-openwrt {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "--help" | "-h" => {
                println!(
                    "Mio OpenWrt Server v{}\n\
                     Usage: kaze-openwrt [OPTIONS]\n\
                       --listen <HOST:PORT>   Web UI listen address (default: 0.0.0.0:9098, env KAZE_LISTEN)\n\
                       --data-dir <PATH>      Config & runtime data directory (default: /etc/kaze on OpenWrt)\n\
                       --password <PASS>      Optional Web UI login password (env KAZE_PASSWORD)\n\
                       --download-core        Download & verify matching Mihomo core binary then exit\n\
                       --cleanup-router       Remove Mio OpenWrt fw4 transparent proxy rules then exit\n\
                       --no-auto-start        Do not auto-start Mihomo core on boot\n",
                    env!("CARGO_PKG_VERSION")
                );
                std::process::exit(0);
            }
            "--listen" => {
                if let Some(v) = args.next() {
                    listen = v;
                }
            }
            "--data-dir" => {
                if let Some(v) = args.next() {
                    data_dir = Some(v);
                }
            }
            "--password" => {
                if let Some(v) = args.next() {
                    password = v;
                }
            }
            "--download-core" => {
                download_core = true;
            }
            "--cleanup-router" => {
                cleanup_router = true;
            }
            "--no-auto-start" => {
                no_auto_start = true;
            }
            _ => {}
        }
    }

    if data_dir.is_none() && Path::new("/etc/openwrt_release").exists() {
        data_dir = Some("/etc/kaze".to_string());
    }

    CliOpts {
        listen,
        data_dir,
        password,
        download_core,
        cleanup_router,
        no_auto_start,
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let opts = parse_cli_opts();
    if opts.cleanup_router {
        let _ = transparent::teardown();
        return Ok(());
    }

    std::env::set_var("KAZE_OPENWRT_MODE", "1");
    if let Some(ref dir) = opts.data_dir {
        std::env::set_var("KAZE_DATA_DIR", dir);
    }

    let mut initial_cfg = store::load_config().unwrap_or_default();
    if transparent::is_openwrt_router() && initial_cfg.subscriptions.is_empty() {
        // Fresh OpenWrt install: enable LAN proxy port access by default, but NEVER auto-enable
        // TUN transparent proxy / DNS hijack before subscriptions are added or while another
        // router proxy (e.g. OpenClash/PassWall) may still be running.
        if !initial_cfg.settings.allow_lan {
            initial_cfg.settings.allow_lan = true;
            let _ = store::save_config(&initial_cfg);
        }
    }

    let core = Arc::new(MihomoManager::new());

    if opts.download_core {
        println!("正在从 MetaCubeX/mihomo 下载适配当前架构的 Mihomo 内核...");
        let (ver, _) = updater::upgrade_mihomo_core(
            &initial_cfg,
            &core,
            |p| check_openwrt_tun_permission(Some(p)).ready,
            false,
        )
        .await?;
        println!(
            "Mihomo 内核 {} 安装完成: {}",
            ver,
            MihomoManager::managed_binary_path().display()
        );
        return Ok(());
    }

    let config_arc = Arc::new(Mutex::new(initial_cfg.clone()));
    let service = AppService::new(config_arc.clone(), core.clone());
    let state = ServerState {
        service,
        password: Arc::new(opts.password.trim().to_string()),
        sessions: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_SESSIONS))),
        failed_logins: Arc::new(Mutex::new(VecDeque::with_capacity(LOGIN_MAX_FAILURES))),
    };

    // File-backed providers must also refresh when LuCI is closed. Probe in
    // small batches to bound router memory and stop if the pool is replaced.
    let scheduler = state.service.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            if !scheduler.core.is_running().await.0 ||
                !matches!(scheduler.refresh_due_providers().await, Ok(n) if n > 0) { continue; }
            let cfg = scheduler.config_clone().await;
            let Ok(pool) = scheduler.core.get_proxies(&cfg).await else { continue };
            for batch in pool.all_nodes.chunks(3) {
                if !scheduler.core.is_running().await.0 { break; }
                {
                    let now = scheduler.config.lock().await;
                    if now.subscription_changes.len() != cfg.subscription_changes.len() ||
                        cfg.subscription_changes.iter().any(|(id, c)| now.subscription_changes.get(id)
                            .is_none_or(|other| other.revision != c.revision)) { break; }
                }
                let mut jobs = tokio::task::JoinSet::new();
                for item in batch {
                    let core = scheduler.core.clone();
                    let cfg = cfg.clone();
                    let name = item.name.clone();
                    jobs.spawn(async move { let _ = core.test_proxy_delay(&cfg, &name).await; });
                }
                while jobs.join_next().await.is_some() {}
            }
        }
    });

    if !opts.no_auto_start {
        let boot_core = core.clone();
        let boot_cfg_arc = config_arc.clone();
        tokio::spawn(async move {
            let mut boot_cfg = boot_cfg_arc.lock().await.clone();
            if let Some(bin) = MihomoManager::find_binary() {
                if boot_cfg.settings.enable_tun {
                    let perm = check_openwrt_tun_permission(Some(&bin));
                    if !perm.ready {
                        let _ = transparent::teardown();
                        boot_cfg.settings.enable_tun = false;
                        {
                            let mut g = boot_cfg_arc.lock().await;
                            g.settings.enable_tun = false;
                            let _ = store::save_config(&g);
                        }
                        boot_core
                            .push_log(
                                "warn",
                                format!("启动保护：已自动关闭透明代理回退至普通模式 — {}", perm.message),
                            )
                            .await;
                    }
                }
                if let Err(e) = boot_core.start(&boot_cfg).await {
                    let _ = transparent::teardown();
                    boot_core
                        .push_log("error", format!("自动启动 Mihomo 内核失败: {}", e))
                        .await;
                } else if let Err(e) = sync_router_transparent(&boot_core, &boot_cfg).await {
                    let _ = transparent::teardown();
                    if boot_cfg.settings.enable_tun {
                        boot_cfg.settings.enable_tun = false;
                        {
                            let mut g = boot_cfg_arc.lock().await;
                            g.settings.enable_tun = false;
                            let _ = store::save_config(&g);
                        }
                        let _ = boot_core.restart(&boot_cfg).await;
                        boot_core
                            .push_log(
                                "error",
                                format!(
                                    "应用 OpenWrt 透明代理规则失败，已自动回退普通模式重启内核防止断网: {}",
                                    e
                                ),
                            )
                            .await;
                    } else {
                        boot_core
                            .push_log("error", format!("同步 OpenWrt 透明代理状态失败: {}", e))
                            .await;
                    }
                }
            } else {
                let _ = transparent::teardown();
                boot_core
                    .push_log(
                        "warn",
                        "尚未检测到 Mihomo 内核二进制文件，请在「设置 → 检查内核更新」中一键在线下载安装",
                    )
                    .await;
            }
        });
    }

    let addr: SocketAddr = opts.listen.parse()?;
    let app = build_router(state.clone());
    println!(
        "Mio OpenWrt Web UI v{} listening on http://{} (data: {})",
        env!("CARGO_PKG_VERSION"),
        addr,
        store::app_data_dir().display()
    );

    let listener = tokio::net::TcpListener::bind(addr).await?;
    let shutdown_core = core.clone();
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let ctrl_c = async {
                let _ = tokio::signal::ctrl_c().await;
            };
            #[cfg(unix)]
            let terminate = async {
                if let Ok(mut sig) =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                {
                    sig.recv().await;
                }
            };
            #[cfg(not(unix))]
            let terminate = std::future::pending::<()>();

            tokio::select! {
                _ = ctrl_c => {},
                _ = terminate => {},
            }
            let _ = transparent::teardown();
            let _ = shutdown_core.stop().await;
        })
        .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_compare_works() {
        assert!(constant_time_eq("secret123", "secret123"));
        assert!(!constant_time_eq("secret123", "secret124"));
        assert!(!constant_time_eq("short", "longer-string"));
    }

    #[test]
    fn parses_meminfo_and_logread_correctly() {
        let mem = "MemTotal:       1048576 kB\nMemFree:         200000 kB\nMemAvailable:    512000 kB\nSwapTotal:       332796 kB\nSwapFree:        300000 kB\n";
        assert_eq!(parse_proc_meminfo(mem), (1048576, 512000, 332796, 300000));

        let raw = "\
Fri Dec 11 13:25:05 2026 daemon.info kaze-openwrt[30757]: Mio OpenWrt Web UI started\n\
Fri Dec 11 13:25:06 2026 daemon.info crond[7032]: unrelated heartbeat\n\
Fri Dec 11 13:31:33 2026 kern.err kernel: Out of memory: Killed process 9566 (clash)\n";
        let filtered = parse_logread_lines(raw, false);
        assert_eq!(filtered.len(), 2);
        assert_eq!(filtered[0].time, "13:25:05");
        assert_eq!(filtered[0].level, "info");
        assert_eq!(filtered[1].level, "error");

        let all = parse_logread_lines(raw, true);
        assert_eq!(all.len(), 3);
    }

    #[tokio::test]
    async fn runtime_and_auth_endpoints_work_end_to_end() {
        let tmp = std::env::temp_dir().join(format!("kaze-owrt-test-{}", Uuid::new_v4()));
        std::env::set_var("KAZE_DATA_DIR", &tmp);

        let service = AppService::new(
            Arc::new(Mutex::new(AppConfig::default())),
            Arc::new(MihomoManager::new()),
        );
        let state = ServerState {
            service,
            password: Arc::new("admin-pass-42".to_string()),
            sessions: Arc::new(Mutex::new(VecDeque::new())),
            failed_logins: Arc::new(Mutex::new(VecDeque::new())),
        };
        let app = build_router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let base = format!("http://{}", addr);

        let rt: serde_json::Value = client
            .get(format!("{}/api/runtime", base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(rt["runtime"], "openwrt");
        assert_eq!(rt["authRequired"], true);
        assert_eq!(rt["authenticated"], false);

        let unauth = client
            .get(format!("{}/api/state", base))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

        let bad_login = client
            .post(format!("{}/api/auth/login", base))
            .json(&serde_json::json!({ "password": "wrong" }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_login.status(), reqwest::StatusCode::UNAUTHORIZED);

        let login_res: serde_json::Value = client
            .post(format!("{}/api/auth/login", base))
            .json(&serde_json::json!({ "password": "admin-pass-42" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let token = login_res["token"].as_str().unwrap().to_string();
        let state_res = client
            .get(format!("{}/api/state", base))
            .header("Authorization", format!("Bearer {}", token))
            .send()
            .await
            .unwrap();
        assert_eq!(state_res.status(), reqwest::StatusCode::OK);

        let guide_res = client
            .get(format!("{}/api/ai-guide", base))
            .header("Authorization", format!("Bearer {}", token))
            .send()
            .await
            .unwrap();
        assert_eq!(guide_res.status(), reqwest::StatusCode::OK);
        assert!(guide_res
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("text/markdown"));
        let guide_md = guide_res.text().await.unwrap();
        assert!(guide_md.contains("get_lan_devices"));
        assert!(guide_md.contains("/mcp"));
        assert!(guide_md.contains("Mio YAML 全局覆写编写教程"));

        // Verify OpenWrt MCP endpoint exposes full router tools & hides desktop-only tools
        let mcp_res: serde_json::Value = client
            .post(format!("{}/mcp", base))
            .header("Authorization", format!("Bearer {}", token))
            .json(&serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/list",
                "params": {}
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let tool_names: Vec<&str> = mcp_res["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(tool_names.contains(&"get_lan_devices"));
        assert!(tool_names.contains(&"save_proxy_group"));
        assert!(tool_names.contains(&"set_subscription_update_proxy"));
        assert!(!tool_names.contains(&"toggle_system_proxy"));

        let root_res = client.get(format!("{}/", base)).send().await.unwrap();
        assert_eq!(root_res.status(), reqwest::StatusCode::OK);
        let ct = root_res
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap();
        assert!(ct.contains("text/html"));

        srv.abort();
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
