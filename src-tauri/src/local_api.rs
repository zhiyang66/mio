use crate::sysproxy;
use axum::extract::{Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use kaze_core::config_gen;
use kaze_core::mcp::{
    handle_mcp_request_with_bridge, BoxFuture, McpHostBridge, McpRuntimeInfo,
};
use kaze_core::mihomo::MihomoManager;
use kaze_core::models::{AppConfig, AppSettings, LocalApiStatus};
use kaze_core::service::AppService;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::{oneshot, Mutex};
use tower_http::limit::RequestBodyLimitLayer;

const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

type StateChangedHook = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
struct LocalMcpState {
    service: AppService,
    bind_port: u16,
    on_state_changed: Option<StateChangedHook>,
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
    on_state_changed: Arc<Mutex<Option<StateChangedHook>>>,
}

impl LocalApiManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a non-blocking callback invoked after state-mutating MCP calls succeed
    /// so the Desktop tray menu and open GUI stay in sync.
    pub async fn set_state_changed_hook(&self, hook: StateChangedHook) {
        let mut slot = self.on_state_changed.lock().await;
        *slot = Some(hook);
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

    /// Reconciles the local MCP HTTP server (`POST /mcp`) with `cfg.settings`.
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
            .map_err(|e| format!("无效的本地 MCP 监听地址 {}: {}", addr_str, e))?;

        let listener = match tokio::net::TcpListener::bind(sock_addr).await {
            Ok(l) => l,
            Err(e) => {
                let msg = format!(
                    "启动本地 MCP 服务失败（{} 被占用或无权限）：{}",
                    addr_str, e
                );
                let mut rt = self.inner.lock().await;
                rt.running = false;
                rt.bind_addr = addr_str;
                rt.port = port;
                rt.allow_lan = allow_lan;
                rt.last_error = Some(msg.clone());
                return Err(msg);
            }
        };

        let hook = self.on_state_changed.lock().await.clone();
        let mcp_state = LocalMcpState {
            service: service.clone(),
            bind_port: port,
            on_state_changed: hook,
        };
        let router = build_router(mcp_state);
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
                    "桌面端本地 MCP 服务已启动：http://{}/mcp（需 Bearer Token 鉴权）",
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

struct DesktopMcpBridge {
    service: AppService,
}

impl McpHostBridge for DesktopMcpBridge {
    fn start_core<'a>(&'a self) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let cfg = self.service.config_clone().await;
            self.service
                .core
                .start(&cfg)
                .await
                .map_err(|e| e.to_string())?;
            if cfg.settings.system_proxy {
                let _ = sysproxy::apply_system_proxy(
                    true,
                    cfg.settings.mixed_port,
                    &cfg.settings.bypass_domains,
                );
            }
            Ok(())
        })
    }

    fn stop_core<'a>(&'a self) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let cfg = self.service.config_clone().await;
            if cfg.settings.system_proxy {
                let _ = sysproxy::apply_system_proxy(false, cfg.settings.mixed_port, &[]);
            }
            self.service.core.stop().await.map_err(|e| e.to_string())
        })
    }

    fn restart_core<'a>(&'a self) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let cfg = self.service.config_clone().await;
            self.service
                .core
                .restart(&cfg)
                .await
                .map_err(|e| e.to_string())?;
            if cfg.settings.system_proxy {
                let _ = sysproxy::apply_system_proxy(
                    true,
                    cfg.settings.mixed_port,
                    &cfg.settings.bypass_domains,
                );
            }
            Ok(())
        })
    }

    fn clear_cache<'a>(&'a self) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.service
                .clear_cache_core()
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
    }

    fn toggle_system_proxy<'a>(&'a self, enabled: bool) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let (prev_enabled, mixed_port, bypass) = {
                let cfg = self.service.config_clone().await;
                (
                    cfg.settings.system_proxy,
                    cfg.settings.mixed_port,
                    cfg.settings.bypass_domains,
                )
            };
            sysproxy::apply_system_proxy(enabled, mixed_port, &bypass)
                .map_err(|e| e.to_string())?;
            let mut guard = self.service.config.lock().await;
            guard.settings.system_proxy = enabled;
            if let Err(e) = kaze_core::store::save_config(&guard) {
                guard.settings.system_proxy = prev_enabled;
                let _ = sysproxy::apply_system_proxy(prev_enabled, mixed_port, &bypass);
                return Err(e.to_string());
            }
            Ok(())
        })
    }

    fn toggle_tun<'a>(&'a self, enabled: bool) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if enabled {
                let perm = tokio::task::spawn_blocking(|| {
                    let bin = MihomoManager::find_binary();
                    sysproxy::check_tun_permission(bin.as_deref())
                })
                .await
                .map_err(|e| e.to_string())?;
                if !perm.ready {
                    return Err(format!(
                        "当前尚未完成 TUN 权限授权，无法通过 MCP 直接弹窗提权（请先在桌面客户端 UI 完成一次授权）：{}",
                        perm.message
                    ));
                }
            }
            let (prev_enabled, cfg) = {
                let mut guard = self.service.config.lock().await;
                let prev = guard.settings.enable_tun;
                guard.settings.enable_tun = enabled;
                kaze_core::store::save_config(&guard).map_err(|e| e.to_string())?;
                (prev, guard.clone())
            };
            let (running, _) = self.service.core.is_running().await;
            if running {
                if let Err(err) = self.service.core.restart(&cfg).await {
                    let rollback = {
                        let mut guard = self.service.config.lock().await;
                        guard.settings.enable_tun = prev_enabled;
                        let _ = kaze_core::store::save_config(&guard);
                        guard.clone()
                    };
                    let _ = self.service.core.start(&rollback).await;
                    return Err(format!("切换 TUN 失败，已自动回滚: {}", err));
                }
            } else {
                let _ = config_gen::write_mihomo_config(&cfg);
            }
            Ok(())
        })
    }

    fn apply_updated_settings<'a>(
        &'a self,
        settings: AppSettings,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let outcome = self
                .service
                .update_settings_core(settings)
                .await
                .map_err(|e| e.to_string())?;
            if outcome.new_cfg.settings.system_proxy
                && (outcome.old.mixed_port != outcome.new_cfg.settings.mixed_port
                    || outcome.old.bypass_domains != outcome.new_cfg.settings.bypass_domains)
            {
                let _ = sysproxy::apply_system_proxy(
                    true,
                    outcome.new_cfg.settings.mixed_port,
                    &outcome.new_cfg.settings.bypass_domains,
                );
            }
            Ok(())
        })
    }

    fn get_lan_devices<'a>(&'a self) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move { Err("局域网设备分流仅在 OpenWrt 模式下可用".to_string()) })
    }

    fn get_router_logs<'a>(&'a self, _scope: Option<String>) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move { Err("路由器诊断日志仅在 OpenWrt 模式下可用".to_string()) })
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
    State(state): State<LocalMcpState>,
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
            Json(json!({ "error": "桌面端本地 MCP 服务不允许来自浏览器的跨域 Origin 调用" })),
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
            Json(json!({ "error": "本地 MCP 访问令牌未初始化" })),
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
            Json(json!({ "error": "无效的本地 MCP Bearer Token" })),
        )
            .into_response();
    }

    next.run(req).await
}

async fn post_mcp(
    State(state): State<LocalMcpState>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let mcp_headers = [
        (header::CACHE_CONTROL, "no-store"),
        (
            header::HeaderName::from_static("mcp-protocol-version"),
            kaze_core::mcp::MCP_PROTOCOL_LATEST,
        ),
    ];

    let payload: Value = match serde_json::from_slice(&body) {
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
        mcp_endpoint_url: format!("http://{}/mcp", host_part),
        is_openwrt: false,
        tun_permission,
    };
    let bridge = DesktopMcpBridge {
        service: state.service.clone(),
    };
    let is_mutating_tool = payload
        .get("method")
        .and_then(|v| v.as_str())
        == Some("tools/call")
        && payload
            .get("params")
            .and_then(|p| p.get("name"))
            .and_then(|v| v.as_str())
            .map(|n| {
                !(n.starts_with("get_")
                    || n.starts_with("test_")
                    || n.starts_with("inspect_")
                    || n.starts_with("probe_")
                    || n.starts_with("query_")
                    || n.starts_with("search_")
                    || n.starts_with("check_")
                    || n.starts_with("parse_")
                    || n.starts_with("validate_")
                    || n.starts_with("export_")
                    || n.starts_with("pull_")
                    || n == "run_leak_test")
            })
            .unwrap_or(false);

    match handle_mcp_request_with_bridge(&state.service, &runtime, &bridge, payload).await {
        Some(resp) => {
            if is_mutating_tool
                && resp.get("error").is_none()
                && resp
                    .get("result")
                    .and_then(|r| r.get("isError"))
                    .and_then(|v| v.as_bool())
                    != Some(true)
            {
                if let Some(ref hook) = state.on_state_changed {
                    hook();
                }
            }
            (StatusCode::OK, mcp_headers, Json(resp)).into_response()
        }
        None => (StatusCode::ACCEPTED, mcp_headers).into_response(),
    }
}

fn build_router(state: LocalMcpState) -> Router {
    Router::new()
        .route("/mcp", post(post_mcp))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            security_middleware,
        ))
        .layer(RequestBodyLimitLayer::new(MAX_BODY_BYTES))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn local_mcp_server_enforces_security_and_removes_legacy_rest_api() {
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
        let app = build_router(LocalMcpState {
            service,
            bind_port: addr.port(),
            on_state_changed: None,
        });

        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let base = format!("http://127.0.0.1:{}", addr.port());

        // 1. Legacy REST endpoints (/api/health, /api/state, /api/ai-guide) must be removed (404)
        for legacy_path in ["/api/health", "/api/state", "/api/ai-guide"] {
            let resp = client
                .get(format!("{}{}", base, legacy_path))
                .header("Authorization", "Bearer mio-test-secret-token-123")
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), 404, "legacy path {} should be gone", legacy_path);
        }

        // 2. POST /mcp without auth -> 401
        let unauth = client
            .post(format!("{}/mcp", base))
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), 401);

        // 3. POST /mcp with wrong token -> 401
        let bad_tok = client
            .post(format!("{}/mcp", base))
            .header("Authorization", "Bearer wrong-token")
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_tok.status(), 401);

        // 4. Cross-site CSRF header -> 403
        let csrf = client
            .post(format!("{}/mcp", base))
            .header("Authorization", "Bearer mio-test-secret-token-123")
            .header("Sec-Fetch-Site", "cross-site")
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}))
            .send()
            .await
            .unwrap();
        assert_eq!(csrf.status(), 403);

        // 5. Browser Origin header -> 403
        let origin_blk = client
            .post(format!("{}/mcp", base))
            .header("Authorization", "Bearer mio-test-secret-token-123")
            .header("Origin", "https://evil.example.com")
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}))
            .send()
            .await
            .unwrap();
        assert_eq!(origin_blk.status(), 403);

        // 6. DNS rebinding foreign Host header -> 403
        let rebind = client
            .post(format!("{}/mcp", base))
            .header("Authorization", "Bearer mio-test-secret-token-123")
            .header("Host", "evil.example.com:19198")
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}))
            .send()
            .await
            .unwrap();
        assert_eq!(rebind.status(), 403);

        // 7. Valid token -> 200 initialize + tools/list + redacted get_state + mio://guide/full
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

        let state_call = client
            .post(format!("{}/mcp", base))
            .header("Authorization", "Bearer mio-test-secret-token-123")
            .json(&json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_state","arguments":{}}}))
            .send()
            .await
            .unwrap();
        assert_eq!(state_call.status(), 200);
        let state_body: Value = state_call.json().await.unwrap();
        let state_text = state_body["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!state_text.contains("super-secret-dav-pass"));
        assert!(!state_text.contains("mio-test-secret-token-123"));

        let guide_read = client
            .post(format!("{}/mcp", base))
            .header("Authorization", "Bearer mio-test-secret-token-123")
            .json(&json!({"jsonrpc":"2.0","id":3,"method":"resources/read","params":{"uri":"mio://guide/full"}}))
            .send()
            .await
            .unwrap();
        assert_eq!(guide_read.status(), 200);
        let guide_body: Value = guide_read.json().await.unwrap();
        let md = guide_body["result"]["contents"][0]["text"].as_str().unwrap();
        assert!(md.contains(&format!("http://127.0.0.1:{}/mcp", addr.port())));
        assert!(md.contains("save_proxy_group"));

        server.abort();
    }
}
