use crate::models::{
    AppSettings, BackupScopes, CustomNode, CustomProxyGroup, CustomRule, DevicePolicy,
    RouteTestRequest, Subscription, TunPermissionInfo, WebDavSyncConfig,
};
use crate::service::AppService;
use serde_json::{json, Value};
use std::future::Future;
use std::pin::Pin;

pub const MCP_PROTOCOL_LATEST: &str = "2025-03-26";
pub const MCP_PROTOCOL_COMPAT: &str = "2024-11-05";
pub const MCP_MAX_BATCH_SIZE: usize = 32;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone)]
pub struct McpRuntimeInfo {
    pub app_version: String,
    pub mcp_endpoint_url: String,
    pub is_openwrt: bool,
    pub tun_permission: TunPermissionInfo,
}

/// Platform bridge allowing shared `kaze-core` MCP tool dispatch to invoke OS-specific
/// operations (Desktop system proxy / TUN / core hooks; OpenWrt fw4 transparent proxy /
/// LAN device discovery / router diagnostic logs).
pub trait McpHostBridge: Send + Sync {
    fn start_core<'a>(&'a self) -> BoxFuture<'a, Result<(), String>>;
    fn stop_core<'a>(&'a self) -> BoxFuture<'a, Result<(), String>>;
    fn restart_core<'a>(&'a self) -> BoxFuture<'a, Result<(), String>>;
    fn clear_cache<'a>(&'a self) -> BoxFuture<'a, Result<(), String>>;
    fn toggle_system_proxy<'a>(&'a self, enabled: bool) -> BoxFuture<'a, Result<(), String>>;
    fn toggle_tun<'a>(&'a self, enabled: bool) -> BoxFuture<'a, Result<(), String>>;
    fn apply_updated_settings<'a>(
        &'a self,
        settings: AppSettings,
    ) -> BoxFuture<'a, Result<(), String>>;
    fn get_lan_devices<'a>(&'a self) -> BoxFuture<'a, Result<Value, String>>;
    fn get_router_logs<'a>(&'a self, scope: Option<String>) -> BoxFuture<'a, Result<Value, String>>;
}

/// Default bridge backed solely by `AppService` (used in unit tests or headless contexts).
pub struct DefaultMcpHostBridge<'a> {
    service: &'a AppService,
}

impl<'a> DefaultMcpHostBridge<'a> {
    pub fn new(service: &'a AppService) -> Self {
        Self { service }
    }
}

impl<'s> McpHostBridge for DefaultMcpHostBridge<'s> {
    fn start_core<'a>(&'a self) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let cfg = self.service.config_clone().await;
            self.service.core.start(&cfg).await.map_err(|e| e.to_string())
        })
    }

    fn stop_core<'a>(&'a self) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move { self.service.core.stop().await.map_err(|e| e.to_string()) })
    }

    fn restart_core<'a>(&'a self) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let cfg = self.service.config_clone().await;
            self.service
                .core
                .restart(&cfg)
                .await
                .map_err(|e| e.to_string())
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

    fn toggle_system_proxy<'a>(&'a self, _enabled: bool) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move { Err("当前运行环境不支持切换桌面系统代理".to_string()) })
    }

    fn toggle_tun<'a>(&'a self, _enabled: bool) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move { Err("当前运行环境不支持通过默认桥接切换 TUN".to_string()) })
    }

    fn apply_updated_settings<'a>(
        &'a self,
        settings: AppSettings,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.service
                .update_settings_core(settings)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
    }

    fn get_lan_devices<'a>(&'a self) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move { Err("局域网设备发现仅在 OpenWrt 模式下可用".to_string()) })
    }

    fn get_router_logs<'a>(&'a self, _scope: Option<String>) -> BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move { Err("路由器诊断日志仅在 OpenWrt 模式下可用".to_string()) })
    }
}

/// Checks whether an MCP payload invokes tools/resources that need live TUN permission probing,
/// allowing HTTP handlers to skip expensive OS probes on unrelated MCP calls.
pub fn mcp_payload_needs_tun_permission(payload: &Value) -> bool {
    match payload {
        Value::Array(items) => items.iter().any(mcp_payload_needs_tun_permission),
        Value::Object(obj) => {
            let method = obj.get("method").and_then(|m| m.as_str()).unwrap_or("");
            let params = obj.get("params");
            if method == "tools/call" {
                return matches!(
                    params.and_then(|p| p.get("name")).and_then(|v| v.as_str()),
                    Some("get_state" | "check_core_update")
                );
            }
            if method == "resources/read" {
                return params
                    .and_then(|p| p.get("uri"))
                    .and_then(|v| v.as_str())
                    == Some("mio://state");
            }
            false
        }
        _ => false,
    }
}

pub fn jsonrpc_parse_error() -> Value {
    jsonrpc_err(Value::Null, -32700, "Parse error: invalid JSON")
}

/// Handles an MCP JSON-RPC 2.0 request using the default `AppService` bridge.
pub async fn handle_mcp_request(
    service: &AppService,
    runtime: &McpRuntimeInfo,
    payload: Value,
) -> Option<Value> {
    let bridge = DefaultMcpHostBridge::new(service);
    handle_mcp_request_with_bridge(service, runtime, &bridge, payload).await
}

/// Handles an MCP JSON-RPC 2.0 request, notification, or batch array over Streamable HTTP (`POST /mcp`).
/// Returns `None` when all items are notifications (no `id`), which the HTTP layer answers with `202 Accepted`.
pub async fn handle_mcp_request_with_bridge(
    service: &AppService,
    runtime: &McpRuntimeInfo,
    bridge: &dyn McpHostBridge,
    payload: Value,
) -> Option<Value> {
    if let Value::Array(items) = payload {
        if items.is_empty() {
            return Some(jsonrpc_err(
                Value::Null,
                -32600,
                "Invalid Request: empty batch",
            ));
        }
        if items.len() > MCP_MAX_BATCH_SIZE {
            return Some(jsonrpc_err(
                Value::Null,
                -32600,
                "Invalid Request: batch size exceeds limit (32)",
            ));
        }
        if items.iter().any(|it| {
            it.as_object()
                .and_then(|o| o.get("method"))
                .and_then(|m| m.as_str())
                == Some("initialize")
        }) {
            return Some(jsonrpc_err(
                Value::Null,
                -32600,
                "Invalid Request: initialize must not be batched",
            ));
        }
        let mut responses = Vec::new();
        for item in items {
            if let Some(resp) = handle_single_mcp_object(service, runtime, bridge, item).await {
                responses.push(resp);
            }
        }
        return if responses.is_empty() {
            None
        } else {
            Some(Value::Array(responses))
        };
    }
    handle_single_mcp_object(service, runtime, bridge, payload).await
}

async fn handle_single_mcp_object(
    service: &AppService,
    runtime: &McpRuntimeInfo,
    bridge: &dyn McpHostBridge,
    payload: Value,
) -> Option<Value> {
    let Some(obj) = payload.as_object() else {
        return Some(jsonrpc_err(
            Value::Null,
            -32600,
            "Invalid Request: expected JSON object",
        ));
    };

    let id = obj.get("id").cloned();
    if let Some(ref raw_id) = id {
        if !matches!(raw_id, Value::String(_) | Value::Number(_) | Value::Null) {
            return Some(jsonrpc_err(
                Value::Null,
                -32600,
                "Invalid Request: id must be string, number, or null",
            ));
        }
    }
    if obj.get("jsonrpc").and_then(|v| v.as_str()) != Some("2.0") {
        return Some(jsonrpc_err(
            id.unwrap_or(Value::Null),
            -32600,
            "Invalid Request: jsonrpc must be \"2.0\"",
        ));
    }

    let method = match obj.get("method").and_then(|m| m.as_str()) {
        Some(m) => m,
        None => {
            return Some(jsonrpc_err(
                id.unwrap_or(Value::Null),
                -32600,
                "Invalid Request: missing string method",
            ));
        }
    };
    let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let req_id = id.unwrap_or(Value::Null);

    match method {
        "initialize" => {
            let client_ver = params
                .get("protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or(MCP_PROTOCOL_LATEST);
            let negotiated = if client_ver == MCP_PROTOCOL_COMPAT {
                MCP_PROTOCOL_COMPAT
            } else {
                MCP_PROTOCOL_LATEST
            };
            Some(jsonrpc_ok(
                req_id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "subscribe": false, "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "mio",
                        "version": runtime.app_version
                    },
                    "instructions": "Mio Mihomo proxy full-control MCP server. ALWAYS prefer native Mio tools over YAML global overrides: use `save_proxy_group` (with `selectedNodes` or `filter`) to create/edit proxy groups, `save_rule`/`toggle_rule` for routing rules, `save_custom_node` for standalone/chained nodes, and `update_settings` for app settings. NEVER hardcode `sub-xxxxxxxx` proxy-provider IDs inside `save_global_override` because single-subscription mode or disabling a subscription omits those providers. Only use `save_global_override` for low-level Mihomo keys not exposed natively (e.g. custom dns/sniffer/hosts/experimental), and always read `mio://guide/yaml`, inspect `get_global_override`, and run `validate_global_override` first."
                }),
            ))
        }
        "ping" => Some(jsonrpc_ok(req_id, json!({}))),
        "resources/list" => Some(jsonrpc_ok(req_id, json!({ "resources": list_resources() }))),
        "resources/read" => {
            let uri = params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
            match read_resource(service, runtime, uri).await {
                Ok(content) => Some(jsonrpc_ok(req_id, json!({ "contents": [content] }))),
                Err((code, msg)) => Some(jsonrpc_err(req_id, code, &msg)),
            }
        }
        "tools/list" => Some(jsonrpc_ok(
            req_id,
            json!({ "tools": list_tools(runtime.is_openwrt) }),
        )),
        "tools/call" => {
            let Some(name) = params
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            else {
                return Some(jsonrpc_err(
                    req_id,
                    -32602,
                    "Invalid params: missing tool name",
                ));
            };
            let args = match params.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(v @ Value::Object(_)) => v.clone(),
                Some(_) => {
                    return Some(jsonrpc_err(
                        req_id,
                        -32602,
                        "Invalid params: arguments must be a JSON object",
                    ));
                }
            };
            match call_tool(service, runtime, bridge, name, args).await {
                Ok(res) => Some(jsonrpc_ok(req_id, res)),
                Err((code, msg)) => Some(jsonrpc_err(req_id, code, &msg)),
            }
        }
        _ => Some(jsonrpc_err(
            req_id,
            -32601,
            &format!("Method not found: {}", method),
        )),
    }
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn jsonrpc_err(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

fn tool_text_ok(text: String) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false
    })
}

fn tool_json_ok(val: &Value) -> Value {
    let text = serde_json::to_string_pretty(val).unwrap_or_else(|_| "{}".to_string());
    tool_text_ok(text)
}

fn tool_err(msg: impl Into<String>) -> Value {
    json!({
        "content": [{ "type": "text", "text": msg.into() }],
        "isError": true
    })
}

fn redact_generated_yaml(yaml: &str) -> String {
    const SENSITIVE_PROXY_KEYS: &[&str] = &[
        "password",
        "uuid",
        "private-key",
        "psk",
        "auth-str",
        "obfs-password",
        "salamander-pass",
        "token",
        "username",
    ];

    if let Ok(mut doc) = serde_yaml::from_str::<serde_yaml::Value>(yaml) {
        if let Some(root) = doc.as_mapping_mut() {
            let secret_key = serde_yaml::Value::String("secret".to_string());
            if root.contains_key(&secret_key) {
                root.insert(secret_key, serde_yaml::Value::String("********".to_string()));
            }
            let providers_key = serde_yaml::Value::String("proxy-providers".to_string());
            if let Some(serde_yaml::Value::Mapping(provs)) = root.get_mut(&providers_key) {
                let url_key = serde_yaml::Value::String("url".to_string());
                for (_, pval) in provs.iter_mut() {
                    if let Some(pm) = pval.as_mapping_mut() {
                        if let Some(raw_url) = pm.get(&url_key).and_then(|v| v.as_str()) {
                            let redacted = crate::models::redact_url_for_mcp(raw_url);
                            pm.insert(url_key.clone(), serde_yaml::Value::String(redacted));
                        }
                    }
                }
            }
            let proxies_key = serde_yaml::Value::String("proxies".to_string());
            if let Some(serde_yaml::Value::Sequence(proxies)) = root.get_mut(&proxies_key) {
                for p in proxies.iter_mut() {
                    if let Some(pm) = p.as_mapping_mut() {
                        for k in SENSITIVE_PROXY_KEYS {
                            let yk = serde_yaml::Value::String((*k).to_string());
                            if pm.contains_key(&yk) {
                                pm.insert(yk, serde_yaml::Value::String("********".to_string()));
                            }
                        }
                    }
                }
            }
        }
        if let Ok(rendered) = serde_yaml::to_string(&doc) {
            return rendered;
        }
    }

    yaml.lines()
        .map(|line| {
            let trimmed = line.trim_start();
            if trimmed.starts_with("secret:") {
                let indent_len = line.len() - trimmed.len();
                format!("{}secret: \"********\"", &line[..indent_len])
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn list_resources() -> Value {
    json!([
        {
            "uri": "mio://guide/yaml",
            "name": "Mio YAML 全局覆写编写教程",
            "description": "Mio YAML 全局覆写深度合并规则、7 个列表操作符、受保护字段、当前实例可用策略组与避坑规范（修改覆写前必读）",
            "mimeType": "text/markdown"
        },
        {
            "uri": "mio://guide/full",
            "name": "Mio 完整实时 MCP 操作手册",
            "description": "当前运行中 Mio 实例的完整 MCP 工具目录、端口状态、可用策略组与 YAML 全局覆写规范",
            "mimeType": "text/markdown"
        },
        {
            "uri": "mio://state",
            "name": "Mio 当前脱敏运行状态",
            "description": "当前配置、内核运行状态、订阅、策略组、规则与设置快照（敏感密钥已脱敏）",
            "mimeType": "application/json"
        }
    ])
}

async fn read_resource(
    service: &AppService,
    runtime: &McpRuntimeInfo,
    uri: &str,
) -> Result<Value, (i64, String)> {
    match uri {
        "mio://guide/yaml" => {
            let md = service
                .render_ai_guide(
                    runtime.mcp_endpoint_url.clone(),
                    runtime.is_openwrt,
                    Some("yaml"),
                )
                .await;
            Ok(json!({
                "uri": uri,
                "mimeType": "text/markdown",
                "text": md
            }))
        }
        "mio://guide/full" => {
            let md = service
                .render_ai_guide(runtime.mcp_endpoint_url.clone(), runtime.is_openwrt, None)
                .await;
            Ok(json!({
                "uri": uri,
                "mimeType": "text/markdown",
                "text": md
            }))
        }
        "mio://state" => {
            let mut snap = service.snapshot(runtime.tun_permission.clone()).await;
            snap.config = snap.config.redacted_for_mcp();
            let text = serde_json::to_string_pretty(&snap).unwrap_or_else(|_| "{}".to_string());
            Ok(json!({
                "uri": uri,
                "mimeType": "application/json",
                "text": text
            }))
        }
        _ => Err((-32002, format!("Resource not found: {}", uri))),
    }
}

fn empty_schema() -> Value {
    json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    })
}

fn list_tools(is_openwrt: bool) -> Value {
    let mut tools = vec![
        // ---------- 1. Core & Runtime ----------
        json!({
            "name": "get_state",
            "description": "获取 Mio 当前脱敏全局运行状态（内核运行情况、代理模式、订阅、策略组、规则、自建节点、设备策略与设置）",
            "inputSchema": empty_schema()
        }),
        json!({
            "name": "start_core",
            "description": "启动 Mihomo 内核并同步当前平台的系统代理或透明代理状态",
            "inputSchema": empty_schema()
        }),
        json!({
            "name": "stop_core",
            "description": "停止 Mihomo 内核并自动清理系统代理或透明代理规则",
            "inputSchema": empty_schema()
        }),
        json!({
            "name": "restart_core",
            "description": "重启 Mihomo 内核（重新生成配置并重新加载）",
            "inputSchema": empty_schema()
        }),
        json!({
            "name": "clear_cache",
            "description": "清除 Fake-IP 与规则集缓存并重启重建内核会话",
            "inputSchema": empty_schema()
        }),
        json!({
            "name": "set_mode",
            "description": "切换代理运行模式（rule 规则分流 / global 全局代理 / direct 全部直连）",
            "inputSchema": {
                "type": "object",
                "required": ["mode"],
                "properties": {
                    "mode": {
                        "type": "string",
                        "enum": ["rule", "global", "direct"],
                        "description": "目标代理模式"
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "toggle_tun",
            "description": if is_openwrt {
                "开启或关闭 OpenWrt 透明代理（TUN + fw4 转发与 DNS 劫持）"
            } else {
                "开启或关闭桌面端虚拟网卡 TUN 模式（需先在桌面端完成一次免密/UAC授权）"
            },
            "inputSchema": {
                "type": "object",
                "required": ["enabled"],
                "properties": {
                    "enabled": { "type": "boolean", "description": "是否启用 TUN / 透明代理" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "get_generated_yaml",
            "description": "查看当前生效的完整 Mihomo 运行时 config.yaml（已自动脱敏 secret 字段）",
            "inputSchema": empty_schema()
        }),
        // ---------- 2. Proxies & Strategy Groups ----------
        json!({
            "name": "get_proxies",
            "description": "获取所有策略组、当前选中节点、完整物理节点池与延迟状态",
            "inputSchema": empty_schema()
        }),
        json!({
            "name": "select_proxy",
            "description": "切换指定策略组的当前出站节点",
            "inputSchema": {
                "type": "object",
                "required": ["group", "name"],
                "properties": {
                    "group": { "type": "string", "description": "策略组名称" },
                    "name": { "type": "string", "description": "目标节点或子策略名" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "test_proxy_delay",
            "description": "测试单个物理节点的实时延迟（毫秒）",
            "inputSchema": {
                "type": "object",
                "required": ["name"],
                "properties": {
                    "name": { "type": "string", "description": "节点准确名称（来自 get_proxies）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "test_group_delay",
            "description": "批量测试指定策略组内全部节点的延迟",
            "inputSchema": {
                "type": "object",
                "required": ["group"],
                "properties": {
                    "group": { "type": "string", "description": "策略组名称" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "save_proxy_group",
            "description": "【推荐】新建或编辑原生策略分组（支持 select/url-test/fallback/load-balance、selectedNodes 指定具体物理节点、filter 正则筛选与 subscriptionIds 限定订阅）；始终优先于全局覆写建组",
            "inputSchema": {
                "type": "object",
                "required": ["name", "groupType"],
                "properties": {
                    "id": { "type": "string", "description": "可选：编辑已有分组时传入其 ID；新建时留空自动生成" },
                    "name": { "type": "string", "description": "策略分组名称（如 订阅更新专线、日本低延迟）" },
                    "groupType": {
                        "type": "string",
                        "enum": ["select", "url-test", "fallback", "load-balance"],
                        "description": "策略组类型"
                    },
                    "selectedNodes": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "可选：明确指定的物理节点准确名称列表（非空时精准锁定这些节点，自动兼容多订阅前缀变化）"
                    },
                    "filter": { "type": "string", "description": "可选：正则过滤表达式（当 selectedNodes 为空时生效）" },
                    "subscriptionIds": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "可选：限定纳入的订阅 ID 列表（留空表示全部已启用订阅）"
                    },
                    "testUrl": { "type": "string", "description": "可选：测速 URL（留空沿用全局设置）" },
                    "interval": { "type": "integer", "minimum": 0, "description": "测速间隔至少 30 秒，URL-Test 设为 0 或省略时沿用全局设置" },
                    "comment": { "type": "string", "description": "可选：中文备注说明" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "delete_proxy_group",
            "description": "按 ID 删除自定义策略分组（关联规则与设备策略会自动回退到主分组）",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string", "description": "策略分组 ID（来自 get_state）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "reorder_proxy_groups",
            "description": "按 ID 列表重新排序多合一模式下的策略分组",
            "inputSchema": {
                "type": "object",
                "required": ["ids"],
                "properties": {
                    "ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "按目标顺序排列的策略组 ID 列表"
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "reorder_single_sub_groups",
            "description": "调整单订阅独占模式下指定订阅原生策略分组的展示顺序",
            "inputSchema": {
                "type": "object",
                "required": ["subId", "names"],
                "properties": {
                    "subId": { "type": "string", "description": "订阅 ID" },
                    "names": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "按目标顺序排列的原生策略组名列表"
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "probe_node_exit",
            "description": "静默探测指定单个节点的出口 IP、地理归属、ASN 与 AI/流媒体解锁状态（不中断当前全局连接）",
            "inputSchema": {
                "type": "object",
                "required": ["nodeName"],
                "properties": {
                    "nodeName": { "type": "string", "description": "节点准确名称（来自 get_proxies）" }
                },
                "additionalProperties": false
            }
        }),
        // ---------- 3. Subscriptions & Custom / Chained Nodes ----------
        json!({
            "name": "import_url_subscription",
            "description": "通过远程 HTTP/HTTPS 订阅链接导入新订阅并热重载；可选指定更新通道（DIRECT、代理组名将逐节点轮询直到成功，或单个节点名）",
            "inputSchema": {
                "type": "object",
                "required": ["url"],
                "properties": {
                    "url": { "type": "string", "description": "http:// 或 https:// 订阅地址" },
                    "name": { "type": "string", "description": "可选：自定义订阅显示名称" },
                    "updateProxy": { "type": "string", "description": "可选：更新通道（留空自动、DIRECT 直连、策略分组名则挨个轮询组内节点直到成功，或单个物理节点名）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "save_subscription",
            "description": "新增或编辑订阅元信息（名称、URL、角色 primary/backup、前缀、更新间隔、启用状态、更新代理通道）",
            "inputSchema": {
                "type": "object",
                "required": ["name"],
                "properties": {
                    "id": { "type": "string", "description": "可选：编辑已有订阅时传入 ID；新增时留空" },
                    "name": { "type": "string", "description": "订阅名称" },
                    "kind": { "type": "string", "enum": ["http", "file"], "description": "订阅类型（默认 http）" },
                    "url": { "type": "string", "description": "远程订阅链接（编辑且留空时保留原链接）" },
                    "role": { "type": "string", "enum": ["primary", "backup"], "description": "角色：primary 主力 / backup 备用" },
                    "enabled": { "type": "boolean", "description": "是否启用（默认 true）" },
                    "interval": { "type": "integer", "minimum": 300, "description": "更新间隔秒数（默认 86400）" },
                    "prefix": { "type": "string", "description": "可选：节点前缀标签" },
                    "updateProxy": { "type": ["string", "null"], "description": "可选：更新通道（空字符串或 null 为自动，DIRECT 为直连，代理组名则轮询组内节点，或指定单个节点名）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "save_uploaded_subscription",
            "description": "通过直接传入 Clash/Mihomo YAML 文本创建或覆盖本地订阅配置",
            "inputSchema": {
                "type": "object",
                "required": ["name", "content"],
                "properties": {
                    "id": { "type": "string", "description": "可选：覆盖已有订阅时传入 ID；新建时留空" },
                    "name": { "type": "string", "description": "订阅名称" },
                    "filename": { "type": "string", "description": "可选：文件名（如 custom.yaml）" },
                    "content": { "type": "string", "description": "完整 YAML 内容" },
                    "role": { "type": "string", "enum": ["primary", "backup"], "description": "角色（默认 primary）" },
                    "prefix": { "type": "string", "description": "可选：节点前缀" },
                    "enableNow": { "type": "boolean", "description": "保存后是否立即启用（默认 true）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "get_subscription_yaml",
            "description": "读取指定订阅的本地缓存 YAML 与元信息（订阅 URL 已脱敏）",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string", "description": "订阅 ID" },
                    "maxChars": {
                        "type": "integer",
                        "minimum": 1000,
                        "maximum": 200000,
                        "description": "可选：最多返回字符数（默认 40000，超出将截断提示）"
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "save_subscription_yaml",
            "description": "编辑并保存指定订阅的 YAML 文本及名称/间隔/更新通道并热重载",
            "inputSchema": {
                "type": "object",
                "required": ["id", "yamlContent"],
                "properties": {
                    "id": { "type": "string", "description": "订阅 ID" },
                    "name": { "type": "string", "description": "可选：新订阅名称（留空沿用原名）" },
                    "url": { "type": "string", "description": "可选：远程 URL（留空沿用原 URL）" },
                    "interval": { "type": "integer", "minimum": 300, "description": "可选：更新间隔秒数" },
                    "yamlContent": { "type": "string", "description": "完整 YAML 内容" },
                    "updateProxy": { "type": ["string", "null"], "description": "可选：更新代理通道（传空字符串或 null 重置为自动，不传则保留原值）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "set_subscription_update_proxy",
            "description": "为指定远程 HTTP 订阅设置更新通道：自动（留空/null）、DIRECT 直连、策略分组名（拉取时逐节点轮询直到成功）或单个物理节点名",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string", "description": "订阅 ID" },
                    "updateProxy": { "type": ["string", "null"], "description": "更新通道：空字符串或 null=自动，DIRECT=直连，策略分组名=逐节点轮询，或物理节点名" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "inspect_subscription_config",
            "description": "轻量解析指定订阅自带的原生策略分组、节点数与规则摘要",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string", "description": "订阅 ID" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "toggle_subscription",
            "description": "多合一模式下启用或停用指定订阅（自动热重载，失败自动回滚）",
            "inputSchema": {
                "type": "object",
                "required": ["id", "enabled"],
                "properties": {
                    "id": { "type": "string", "description": "订阅 ID" },
                    "enabled": { "type": "boolean", "description": "true 启用 / false 停用" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "activate_single_subscription",
            "description": "单订阅独占模式下将指定订阅设为当前激活订阅",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string", "description": "订阅 ID" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "delete_subscription",
            "description": "删除指定订阅及其本地缓存并热重载（失败自动回滚）",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string", "description": "订阅 ID" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "refresh_subscription",
            "description": "手动从远端重新拉取更新单个 HTTP 订阅；支持临时指定 updateProxy（代理组将逐节点轮询直到成功）或沿用订阅已配置的更新通道",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string", "description": "订阅 ID" },
                    "updateProxy": { "type": "string", "description": "可选：本次更新临时使用的代理组/节点或 DIRECT（不传则使用订阅保存的 updateProxy）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "refresh_providers",
            "description": "批量刷新当前模式下的全部已启用远程订阅节点池",
            "inputSchema": empty_schema()
        }),
        json!({
            "name": "parse_node_uris",
            "description": "批量解析节点分享链接（vless/vmess/trojan/ss/hy2/socks5/http 或 ip:port:user:pass）为结构化预览",
            "inputSchema": {
                "type": "object",
                "required": ["rawInput"],
                "properties": {
                    "rawInput": { "type": "string", "description": "单条或多行分享链接文本" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "save_custom_node",
            "description": "新增或编辑自建/链式代理节点（支持分享链接 uri 或从已有订阅克隆 existing，并可配置 dialerProxy 前置中转与目标策略组）",
            "inputSchema": {
                "type": "object",
                "required": ["name", "source"],
                "properties": {
                    "id": { "type": "string", "description": "可选：编辑已有节点时传入 ID；新增时留空" },
                    "name": { "type": "string", "description": "节点显示名称" },
                    "source": { "type": "string", "enum": ["uri", "existing"], "description": "来源：uri 分享链接 / existing 克隆已有订阅节点" },
                    "uri": { "type": "string", "description": "source=uri 时填写分享链接或 ip:port:user:pass" },
                    "sourceSubscriptionId": { "type": "string", "description": "source=existing 时的原订阅 ID" },
                    "sourceNodeName": { "type": "string", "description": "source=existing 时的原节点准确名称" },
                    "dialerProxy": { "type": ["string", "null"], "description": "可选：前置中转节点或策略组名（链式代理）" },
                    "targetGroups": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "可选：要注入的目标策略组名列表（留空注入主分组）"
                    },
                    "enabled": { "type": "boolean", "description": "是否启用（默认 true）" },
                    "comment": { "type": "string", "description": "可选备注" },
                    "selectAfterSave": { "type": "boolean", "description": "保存后是否在目标分组中立即选中该节点（默认 false）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "toggle_custom_node",
            "description": "启用或停用指定自建/链式代理节点",
            "inputSchema": {
                "type": "object",
                "required": ["id", "enabled"],
                "properties": {
                    "id": { "type": "string", "description": "自建节点 ID" },
                    "enabled": { "type": "boolean", "description": "是否启用" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "delete_custom_node",
            "description": "按 ID 删除自建/链式代理节点",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string", "description": "自建节点 ID" }
                },
                "additionalProperties": false
            }
        }),
        // ---------- 4. Rules, Rule-Sets & Diagnostics ----------
        json!({
            "name": "save_rule",
            "description": "新增或编辑高优先级手动分流规则并持久化热重载（在多合一与单订阅模式下均置顶生效）",
            "inputSchema": {
                "type": "object",
                "required": ["ruleType", "payload", "action"],
                "properties": {
                    "id": { "type": "string", "description": "可选：编辑已有规则时传入其 ID；新增时留空" },
                    "ruleType": {
                        "type": "string",
                        "enum": [
                            "DOMAIN-SUFFIX",
                            "DOMAIN",
                            "DOMAIN-KEYWORD",
                            "IP-CIDR",
                            "IP-CIDR6",
                            "GEOIP",
                            "GEOSITE",
                            "PROCESS-NAME",
                            "RULE-SET"
                        ]
                    },
                    "payload": { "type": "string", "description": "匹配值（如 openai.com、192.168.1.0/24、chrome）" },
                    "action": { "type": "string", "description": "目标策略组名、DIRECT 或 REJECT" },
                    "comment": { "type": "string", "description": "可选备注" },
                    "enabled": { "type": "boolean", "description": "是否启用（默认 true）" },
                    "noResolve": { "type": "boolean", "description": "IP 类规则是否跳过 DNS 解析（默认 false）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "toggle_rule",
            "description": "启用或停用指定规则（可用于手动规则或内置场景规则）",
            "inputSchema": {
                "type": "object",
                "required": ["id", "enabled"],
                "properties": {
                    "id": { "type": "string", "description": "规则 ID（来自 get_state）" },
                    "enabled": { "type": "boolean", "description": "true 启用 / false 停用" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "delete_rule",
            "description": "按 ID 删除一条自定义分流规则并热重载",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string", "description": "规则 ID（来自 get_state）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "apply_builtin_ruleset",
            "description": "恢复客户端内置推荐策略分组与场景规则（保留用户的手动自定义规则）",
            "inputSchema": empty_schema()
        }),
        json!({
            "name": "get_rule_providers",
            "description": "获取 25 份内置 .mrs 规则集列表、条数与最后同步时间",
            "inputSchema": empty_schema()
        }),
        json!({
            "name": "update_rule_provider",
            "description": "在线同步更新指定名称的内置规则集",
            "inputSchema": {
                "type": "object",
                "required": ["name"],
                "properties": {
                    "name": { "type": "string", "description": "规则集名称（如 geosite-cn、ai-intl、reject-ads）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "test_route",
            "description": "按 Mio 真实四层优先级离线模拟指定域名或 IP 的路由匹配过程，返回命中阶段、规则与完整出站链路",
            "inputSchema": {
                "type": "object",
                "required": ["target"],
                "properties": {
                    "target": { "type": "string", "description": "目标域名或 IP（如 chatgpt.com、1.1.1.1）" },
                    "processName": { "type": "string", "description": "可选：发起连接的进程名（桌面端）" },
                    "sourceIp": { "type": "string", "description": "可选：局域网源设备 IP（OpenWrt 设备分流模拟）" }
                },
                "additionalProperties": false
            }
        }),
        // ---------- 5. Traffic, Connections & Logs ----------
        json!({
            "name": "get_traffic",
            "description": "获取当前实时上行/下行吞吐速率（字节/秒）",
            "inputSchema": empty_schema()
        }),
        json!({
            "name": "get_traffic_stats",
            "description": "获取近 1-90 天历史流量统计、每日/每小时趋势、分流占比及 Top 应用/设备、节点、域名排行",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "days": {
                        "type": "integer",
                        "description": "统计天数（1-90，默认 7）",
                        "minimum": 1,
                        "maximum": 90
                    },
                    "end": {
                        "type": "string",
                        "description": "可选：统计截止日期（YYYY-MM-DD，默认今天）"
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "clear_traffic_stats",
            "description": "清空本地持久化保存的 90 天历史流量统计数据",
            "inputSchema": empty_schema()
        }),
        json!({
            "name": "get_connections",
            "description": "获取当前活跃连接快照、已关闭缓冲与本次会话总流量",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": {
                        "type": "integer",
                        "description": "最多返回的活跃连接条数（默认 50，最大 200）",
                        "minimum": 1,
                        "maximum": 200
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "close_connection",
            "description": "断开指定 ID 的单条活跃连接",
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string", "description": "连接 ID（来自 get_connections）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "close_all_connections",
            "description": "断开当前全部活跃连接（使新规则或新节点立即对长连接生效）",
            "inputSchema": empty_schema()
        }),
        json!({
            "name": "get_logs",
            "description": "获取近期 Mihomo 内核日志用于故障排查",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": {
                        "type": "integer",
                        "description": "最多返回的最新日志条数（默认 80，最大 300）",
                        "minimum": 1,
                        "maximum": 300
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "clear_logs",
            "description": "清空内存中的内核运行日志缓冲",
            "inputSchema": empty_schema()
        }),
        // ---------- 6. Settings, Global Override, Updates & Sync ----------
        json!({
            "name": "update_settings",
            "description": "按字段增量更新 Mio 常规与网络设置（自动热重载/按需重启与失败回滚；受保护的鉴权令牌与 MCP 监听配置不可通过此工具修改）",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["rule", "global", "direct"] },
                    "useClientRules": { "type": "boolean", "description": "true 多合一合并模式 / false 单订阅独占模式" },
                    "activeSingleSubId": { "type": ["string", "null"], "description": "单订阅模式激活的订阅 ID" },
                    "mixedPort": { "type": "integer", "minimum": 1024, "maximum": 65535 },
                    "allowLan": { "type": "boolean" },
                    "ipv6": { "type": "boolean" },
                    "dnsFakeIp": { "type": "boolean", "description": "true Fake-IP / false Redir-Host" },
                    "tunStack": { "type": "string", "enum": ["mixed", "system", "gvisor"] },
                    "tunStrictRoute": { "type": "boolean" },
                    "autoCloseConnections": { "type": "boolean" },
                    "enableSniffer": { "type": "boolean" },
                    "tcpConcurrent": { "type": "boolean" },
                    "unifiedDelay": { "type": "boolean" },
                    "logLevel": { "type": "string", "enum": ["debug", "info", "warning", "error", "silent"] },
                    "testUrl": { "type": "string" },
                    "urlTestInterval": { "type": "integer", "minimum": 30, "maximum": 86400 },
                    "avoidHighRateInAuto": { "type": "boolean", "description": "自动测速/优选与容灾池优先避让高倍率节点（如 2x/3x/高倍），若无普通节点则自动回退" },
                    "resolveCnIpForDirect": { "type": "boolean", "description": "使用国内 DoH（阿里/腾讯）解析未收录域名以判定大陆 IP 直连（默认开启；关闭后 geoip-cn/GEOIP,CN 强制 no-resolve 以严防 DNS 泄露）" },
                    "extraExcludeKeywords": { "type": "array", "items": { "type": "string" }, "description": "自定义节点排除关键词列表（大小写不敏感子串匹配）" },
                    "keepNodeKeywords": { "type": "array", "items": { "type": "string" }, "description": "强制保留节点关键词列表（优先于内置信息过滤与自定义排除）" },
                    "bypassDomains": { "type": "array", "items": { "type": "string" } },
                    "fakeIpFilterExtra": { "type": "array", "items": { "type": "string" } },
                    "theme": { "type": "string", "enum": ["light", "dark", "mist", "sakura", "aurora", "midnight"] },
                    "autoStartCore": { "type": "boolean" },
                    "autoCheckUpdate": { "type": "boolean" },
                    "updateCheckIntervalMins": { "type": "integer", "minimum": 15, "maximum": 1440 }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "get_yaml_override_guide",
            "description": "读取 Mio YAML 全局覆写完整编写教程（含当前实例可用策略组、7 个列表操作符与避坑规范）",
            "inputSchema": empty_schema()
        }),
        json!({
            "name": "get_global_override",
            "description": "读取当前已保存的 YAML 全局覆写配置（enabled 开关与 yaml 内容）",
            "inputSchema": empty_schema()
        }),
        json!({
            "name": "validate_global_override",
            "description": "使用真实 mihomo -t 内核校验 YAML 全局覆写是否合法（调用 save_global_override 前必须先预检）",
            "inputSchema": {
                "type": "object",
                "required": ["yaml"],
                "properties": {
                    "yaml": { "type": "string", "description": "待校验的覆写 YAML 全文" },
                    "enabled": { "type": "boolean", "description": "是否启用覆写（默认 true）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "save_global_override",
            "description": "保存 YAML 全局覆写并热重载 Mihomo 内核（仅用于底层 Mihomo 字段定制，建策略组/规则请用 save_proxy_group / save_rule）",
            "inputSchema": {
                "type": "object",
                "required": ["yaml", "enabled"],
                "properties": {
                    "yaml": { "type": "string", "description": "完整的覆写 YAML 文本" },
                    "enabled": { "type": "boolean", "description": "是否开启全局覆写" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "check_app_update",
            "description": "检查 Mio 客户端最新版本（内置限流切节点与回退直连）",
            "inputSchema": empty_schema()
        }),
        json!({
            "name": "check_core_update",
            "description": "检查 Mihomo Meta 内核最新版本",
            "inputSchema": empty_schema()
        }),
        json!({
            "name": "export_backup",
            "description": "导出配置备份 JSON（支持可选 scopes 与 passphrase 端到端加密）",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scopes": {
                        "type": "object",
                        "properties": {
                            "subscriptions": { "type": "boolean" },
                            "manualRules": { "type": "boolean" },
                            "proxyGroups": { "type": "boolean" },
                            "customNodes": { "type": "boolean" },
                            "devicePolicies": { "type": "boolean" },
                            "includeLocalYaml": { "type": "boolean" },
                            "globalOverride": { "type": "boolean" }
                        },
                        "additionalProperties": false
                    },
                    "passphrase": { "type": ["string", "null"], "description": "可选：加密口令（AES-256-GCM）" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "inspect_backup",
            "description": "解析配置备份 JSON 并返回导入差异统计预览",
            "inputSchema": {
                "type": "object",
                "required": ["rawJson"],
                "properties": {
                    "rawJson": { "type": "string", "description": "备份 JSON 全文" },
                    "passphrase": { "type": ["string", "null"], "description": "若备份已加密，传入解密口令" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "import_backup",
            "description": "导入配置备份并热重载（自动隔离本机系统代理/TUN/端口/令牌设置，失败自动回滚）",
            "inputSchema": {
                "type": "object",
                "required": ["rawJson", "mode"],
                "properties": {
                    "rawJson": { "type": "string", "description": "备份 JSON 全文" },
                    "mode": { "type": "string", "enum": ["merge", "overwrite", "replace"], "description": "merge 智能合并 / overwrite（或 replace）完全覆盖" },
                    "passphrase": { "type": ["string", "null"], "description": "可选：解密口令" },
                    "scopes": {
                        "type": "object",
                        "properties": {
                            "subscriptions": { "type": "boolean" },
                            "manualRules": { "type": "boolean" },
                            "proxyGroups": { "type": "boolean" },
                            "customNodes": { "type": "boolean" },
                            "devicePolicies": { "type": "boolean" },
                            "includeLocalYaml": { "type": "boolean" },
                            "globalOverride": { "type": "boolean" }
                        },
                        "additionalProperties": false
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "test_webdav",
            "description": "测试当前已保存（或临时指定）的 WebDAV 云同步连接连通性",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string" },
                    "username": { "type": "string" },
                    "password": { "type": "string" },
                    "fileName": { "type": "string" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "push_webdav",
            "description": "将当前配置推送至已配置的 WebDAV 服务器",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "passphrase": { "type": ["string", "null"], "description": "可选：加密口令" },
                    "scopes": {
                        "type": "object",
                        "properties": {
                            "subscriptions": { "type": "boolean" },
                            "manualRules": { "type": "boolean" },
                            "proxyGroups": { "type": "boolean" },
                            "customNodes": { "type": "boolean" },
                            "devicePolicies": { "type": "boolean" },
                            "includeLocalYaml": { "type": "boolean" },
                            "globalOverride": { "type": "boolean" }
                        },
                        "additionalProperties": false
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "pull_webdav_inspect",
            "description": "从已配置的 WebDAV 拉取远端备份并预览差异（不直接覆盖本地）",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "passphrase": { "type": ["string", "null"], "description": "可选：解密口令" }
                },
                "additionalProperties": false
            }
        }),
    ];

    if is_openwrt {
        tools.extend([
            json!({
                "name": "get_lan_devices",
                "description": "（OpenWrt）获取自动发现的局域网设备列表（DHCP/ARP/活跃连接）及各自设备分流策略",
                "inputSchema": empty_schema()
            }),
            json!({
                "name": "save_device_policy",
                "description": "（OpenWrt）新增或更新局域网设备最高优先级分流策略（高于所有域名与内置规则）",
                "inputSchema": {
                    "type": "object",
                    "required": ["ip", "action"],
                    "properties": {
                        "id": { "type": "string", "description": "可选：更新已有策略时传入 ID" },
                        "ip": { "type": "string", "description": "设备 IPv4/IPv6 或 CIDR（如 192.168.1.50 或 192.168.1.0/24）" },
                        "mac": { "type": "string", "description": "可选：设备 MAC 地址" },
                        "name": { "type": "string", "description": "可选：中文设备备注（如 客厅电视、群晖 NAS）" },
                        "action": { "type": "string", "description": "FOLLOW（跟随规则）、DIRECT（强制直连）、REJECT（禁止联网）或策略组名称" },
                        "enabled": { "type": "boolean", "description": "是否启用（默认 true）" }
                    },
                    "additionalProperties": false
                }
            }),
            json!({
                "name": "delete_device_policy",
                "description": "（OpenWrt）按 ID 删除局域网设备分流策略并热重载",
                "inputSchema": {
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": { "type": "string", "description": "设备策略 ID" }
                    },
                    "additionalProperties": false
                }
            }),
            json!({
                "name": "get_router_logs",
                "description": "（OpenWrt）读取路由器系统日志、fw4 透明代理规则状态与冲突检测摘要",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "scope": {
                            "type": "string",
                            "enum": ["filtered", "all"],
                            "description": "可选：日志过滤范围（filtered 仅保留代理/防火墙关键日志，默认；all 返回完整系统日志）"
                        }
                    },
                    "additionalProperties": false
                }
            }),
        ]);
    } else {
        tools.extend([
            json!({
                "name": "toggle_system_proxy",
                "description": "（桌面端）开启或关闭操作系统 HTTP/SOCKS 系统代理",
                "inputSchema": {
                    "type": "object",
                    "required": ["enabled"],
                    "properties": {
                        "enabled": { "type": "boolean", "description": "true 开启 / false 关闭" }
                    },
                    "additionalProperties": false
                }
            }),
            json!({
                "name": "get_system_processes",
                "description": "（桌面端）获取当前运行中的顶层应用进程列表及内存占用（便于按进程名建 PROCESS-NAME 规则）",
                "inputSchema": empty_schema()
            }),
            json!({
                "name": "run_leak_test",
                "description": "（桌面端）一键检测 DNS、IPv6 与 WebRTC (UDP STUN) 泄露风险，并对比代理出口与直连出口 IP",
                "inputSchema": empty_schema()
            }),
            json!({
                "name": "query_ruleset_entries",
                "description": "（桌面端）分页搜索/查阅指定内置 .mrs 规则集中的域名或 IP 条目",
                "inputSchema": {
                    "type": "object",
                    "required": ["name"],
                    "properties": {
                        "name": { "type": "string", "description": "内置规则集名称（如 geosite-cn、ai-intl、geoip-cn）" },
                        "query": { "type": "string", "description": "可选：过滤关键字（域名/IP 子串）" },
                        "offset": { "type": "integer", "minimum": 0, "description": "分页偏移量（默认 0）" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 200, "description": "单页条数（默认 50，最大 200）" }
                    },
                    "additionalProperties": false
                }
            }),
            json!({
                "name": "search_all_rulesets",
                "description": "（桌面端）跨全部 25 份内置规则集高速反查某域名/IP 归属哪些规则集及当前命中的策略组",
                "inputSchema": {
                    "type": "object",
                    "required": ["query"],
                    "properties": {
                        "query": { "type": "string", "description": "要反查的域名或 IP 片段" },
                        "limitPerSet": { "type": "integer", "minimum": 1, "maximum": 20, "description": "每个规则集最多返回示例条数（默认 5）" }
                    },
                    "additionalProperties": false
                }
            }),
        ]);
    }

    Value::Array(tools)
}

fn parse_string_vec(val: Option<&Value>) -> Vec<String> {
    val.and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn parse_backup_scopes(val: Option<&Value>) -> BackupScopes {
    val.and_then(|v| serde_json::from_value::<BackupScopes>(v.clone()).ok())
        .unwrap_or_default()
}

async fn call_tool(
    service: &AppService,
    runtime: &McpRuntimeInfo,
    bridge: &dyn McpHostBridge,
    name: &str,
    args: Value,
) -> Result<Value, (i64, String)> {
    let out = match name {
        // ---------- 1. Core & Runtime ----------
        "get_state" => {
            let mut snap = service.snapshot(runtime.tun_permission.clone()).await;
            snap.config = snap.config.redacted_for_mcp();
            tool_json_ok(&serde_json::to_value(snap).unwrap_or_else(|_| json!({})))
        }
        "start_core" => match bridge.start_core().await {
            Ok(()) => tool_json_ok(&json!({ "ok": true, "action": "start_core" })),
            Err(e) => tool_err(e),
        },
        "stop_core" => match bridge.stop_core().await {
            Ok(()) => tool_json_ok(&json!({ "ok": true, "action": "stop_core" })),
            Err(e) => tool_err(e),
        },
        "restart_core" => match bridge.restart_core().await {
            Ok(()) => tool_json_ok(&json!({ "ok": true, "action": "restart_core" })),
            Err(e) => tool_err(e),
        },
        "clear_cache" => match bridge.clear_cache().await {
            Ok(()) => tool_json_ok(&json!({ "ok": true, "action": "clear_cache" })),
            Err(e) => tool_err(e),
        },
        "set_mode" => {
            let mode = args
                .get("mode")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if !matches!(mode, "rule" | "global" | "direct") {
                return Ok(tool_err("参数 mode 必须为 rule、global 或 direct"));
            }
            match service.set_mode(mode).await {
                Ok(_) => tool_json_ok(&json!({ "ok": true, "mode": mode })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "toggle_system_proxy" => {
            if runtime.is_openwrt {
                return Ok(tool_err("OpenWrt 使用透明代理，不支持桌面系统代理"));
            }
            let Some(enabled) = args.get("enabled").and_then(|v| v.as_bool()) else {
                return Ok(tool_err("缺少必填布尔参数 enabled"));
            };
            match bridge.toggle_system_proxy(enabled).await {
                Ok(()) => tool_json_ok(&json!({ "ok": true, "systemProxy": enabled })),
                Err(e) => tool_err(e),
            }
        }
        "toggle_tun" => {
            let Some(enabled) = args.get("enabled").and_then(|v| v.as_bool()) else {
                return Ok(tool_err("缺少必填布尔参数 enabled"));
            };
            match bridge.toggle_tun(enabled).await {
                Ok(()) => tool_json_ok(&json!({ "ok": true, "enableTun": enabled })),
                Err(e) => tool_err(e),
            }
        }
        "get_generated_yaml" => match service.get_generated_yaml().await {
            Ok(yaml) => tool_text_ok(redact_generated_yaml(&yaml)),
            Err(e) => tool_err(e.to_string()),
        },

        // ---------- 2. Proxies & Strategy Groups ----------
        "get_proxies" => match service.get_proxies().await {
            Ok(p) => tool_json_ok(&serde_json::to_value(p).unwrap_or_else(|_| json!({}))),
            Err(e) => tool_err(e.to_string()),
        },
        "select_proxy" => {
            let group = args.get("group").and_then(|v| v.as_str()).unwrap_or("");
            let target = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if group.is_empty() || target.is_empty() {
                return Ok(tool_err("缺少必填参数 group 或 name"));
            }
            match service.select_proxy(group, target).await {
                Ok(_) => tool_json_ok(&json!({ "ok": true, "group": group, "selected": target })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "test_proxy_delay" => {
            let node = args
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if node.is_empty() {
                return Ok(tool_err("缺少必填参数 name"));
            }
            match service.test_proxy_delay(node).await {
                Ok(delay) => tool_json_ok(&json!({ "name": node, "delay": delay })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "test_group_delay" => {
            let group = args
                .get("group")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if group.is_empty() {
                return Ok(tool_err("缺少必填参数 group"));
            }
            match service.test_group_delay(group).await {
                Ok(delays) => tool_json_ok(&json!({
                    "group": group,
                    "testedCount": delays.len(),
                    "delays": delays
                })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "save_proxy_group" => {
            let gname = args
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let gtype = args
                .get("groupType")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if gname.is_empty() {
                return Ok(tool_err("缺少必填参数 name"));
            }
            if !matches!(
                gtype.as_str(),
                "select" | "url-test" | "fallback" | "load-balance"
            ) {
                return Ok(tool_err(
                    "参数 groupType 必须为 select、url-test、fallback 或 load-balance",
                ));
            }
            let raw_id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let final_id = if raw_id.is_empty() {
                format!("grp-{}", &uuid::Uuid::new_v4().to_string()[..8])
            } else {
                raw_id
            };
            let existing = service
                .config_clone()
                .await
                .proxy_groups
                .into_iter()
                .find(|g| g.id == final_id);
            let test_url = args
                .get("testUrl")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .or_else(|| existing.as_ref().map(|g| g.test_url.clone()))
                .unwrap_or_default();
            let interval = args
                .get("interval")
                .and_then(|v| v.as_u64())
                .or_else(|| existing.as_ref().map(|g| g.interval))
                .unwrap_or(if gtype == "url-test" { 0 } else { 300 });
            let interval = if gtype == "url-test" && interval == 0 {
                0
            } else {
                interval.max(30)
            };
            let subscription_ids = if args.get("subscriptionIds").is_some() {
                parse_string_vec(args.get("subscriptionIds"))
            } else {
                existing
                    .as_ref()
                    .map(|g| g.subscription_ids.clone())
                    .unwrap_or_default()
            };
            let filter = args
                .get("filter")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| existing.as_ref().map(|g| g.filter.clone()))
                .unwrap_or_default();
            let has_explicit_filter = args
                .get("filter")
                .and_then(|v| v.as_str())
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
            let selected_nodes = if args.get("selectedNodes").is_some() {
                parse_string_vec(args.get("selectedNodes"))
            } else if has_explicit_filter {
                // Switching an existing selectedNodes group to regex filter mode
                Vec::new()
            } else {
                existing
                    .as_ref()
                    .map(|g| g.selected_nodes.clone())
                    .unwrap_or_default()
            };
            let comment = args
                .get("comment")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| existing.as_ref().map(|g| g.comment.clone()))
                .unwrap_or_default();

            let group = CustomProxyGroup {
                id: final_id.clone(),
                name: gname.clone(),
                group_type: gtype.clone(),
                test_url,
                interval,
                subscription_ids,
                selected_nodes: selected_nodes.clone(),
                filter,
                comment,
            };
            match service.save_proxy_group(group).await {
                Ok(()) => tool_json_ok(&json!({
                    "ok": true,
                    "id": final_id,
                    "name": gname,
                    "groupType": gtype,
                    "selectedNodesCount": selected_nodes.len()
                })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "delete_proxy_group" => {
            let id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if id.is_empty() {
                return Ok(tool_err("缺少必填参数 id"));
            }
            let exists = service
                .config_clone()
                .await
                .proxy_groups
                .iter()
                .any(|g| g.id == id);
            if !exists {
                return Ok(tool_err(format!("未找到指定 id 的策略分组: {}", id)));
            }
            match service.delete_proxy_group(id).await {
                Ok(()) => tool_json_ok(&json!({ "ok": true, "deletedId": id })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "reorder_proxy_groups" => {
            let ids = parse_string_vec(args.get("ids"));
            if ids.is_empty() {
                return Ok(tool_err("参数 ids 不能为空"));
            }
            match service.reorder_proxy_groups(ids).await {
                Ok(()) => tool_json_ok(&json!({ "ok": true })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "reorder_single_sub_groups" => {
            let sub_id = args
                .get("subId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let names = parse_string_vec(args.get("names"));
            if sub_id.is_empty() || names.is_empty() {
                return Ok(tool_err("缺少必填参数 subId 或 names"));
            }
            match service.reorder_single_sub_groups(sub_id, names).await {
                Ok(()) => tool_json_ok(&json!({ "ok": true })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "probe_node_exit" => {
            let node = args
                .get("nodeName")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if node.is_empty() {
                return Ok(tool_err("缺少必填参数 nodeName"));
            }
            match service.probe_node_exit(node).await {
                Ok(r) => tool_json_ok(&serde_json::to_value(r).unwrap_or_else(|_| json!({}))),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "run_leak_test" => {
            if runtime.is_openwrt {
                return Ok(tool_err("run_leak_test 仅在桌面端支持"));
            }
            match service.run_leak_test().await {
                Ok(r) => tool_json_ok(&serde_json::to_value(r).unwrap_or_else(|_| json!({}))),
                Err(e) => tool_err(e.to_string()),
            }
        }

        // ---------- 3. Subscriptions & Custom / Chained Nodes ----------
        "import_url_subscription" => {
            let url = args
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if url.is_empty() {
                return Ok(tool_err("缺少必填参数 url"));
            }
            let name = args
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let update_proxy = args
                .get("updateProxy")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            match service.import_url_subscription(url, name, update_proxy).await {
                Ok(()) => tool_json_ok(&json!({ "ok": true })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "save_subscription" => {
            let name = args
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if name.is_empty() {
                return Ok(tool_err("缺少必填参数 name"));
            }
            let raw_id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let existing = if raw_id.is_empty() {
                None
            } else {
                service
                    .config_clone()
                    .await
                    .subscriptions
                    .into_iter()
                    .find(|s| s.id == raw_id)
            };
            let kind = args
                .get("kind")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| existing.as_ref().map(|s| s.kind.clone()))
                .unwrap_or_else(|| "http".to_string());
            let url = args
                .get("url")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| {
                    if s.is_empty() || s == "********" {
                        return false;
                    }
                    if let Some(ref ex) = existing {
                        if ex.kind == "http" && *s == crate::models::redact_url_for_mcp(&ex.url) {
                            return false;
                        }
                    }
                    true
                })
                .or_else(|| existing.as_ref().map(|s| s.url.clone()))
                .unwrap_or_default();
            let role = args
                .get("role")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| existing.as_ref().map(|s| s.role.clone()))
                .unwrap_or_else(|| "primary".to_string());
            let enabled = args
                .get("enabled")
                .and_then(|v| v.as_bool())
                .or_else(|| existing.as_ref().map(|s| s.enabled))
                .unwrap_or(true);
            let interval = args
                .get("interval")
                .and_then(|v| v.as_u64())
                .or_else(|| existing.as_ref().map(|s| s.interval))
                .unwrap_or(86400);
            let prefix = args
                .get("prefix")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| existing.as_ref().map(|s| s.prefix.clone()))
                .unwrap_or_default();
            let update_proxy = if args.as_object().map(|m| m.contains_key("updateProxy")).unwrap_or(false) {
                args.get("updateProxy")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            } else {
                existing.as_ref().and_then(|s| s.update_proxy.clone())
            };
            let sub = Subscription {
                id: raw_id,
                name,
                kind,
                url,
                role,
                enabled,
                interval,
                prefix,
                updated_at: existing.as_ref().and_then(|s| s.updated_at.clone()),
                traffic_info: existing.and_then(|s| s.traffic_info),
                update_proxy,
            };
            // Never allow external callers to copy arbitrary host filesystem paths
            match service.save_subscription(sub, false).await {
                Ok(()) => tool_json_ok(&json!({ "ok": true })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "save_uploaded_subscription" => {
            let name = args
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let content = args
                .get("content")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if name.is_empty() || content.trim().is_empty() {
                return Ok(tool_err("缺少必填参数 name 或 content"));
            }
            let id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let filename = args
                .get("filename")
                .and_then(|v| v.as_str())
                .unwrap_or("custom.yaml")
                .to_string();
            let role = args
                .get("role")
                .and_then(|v| v.as_str())
                .unwrap_or("primary")
                .to_string();
            let prefix = args
                .get("prefix")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let enable_now = args
                .get("enableNow")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            match service
                .save_uploaded_subscription(id, name, filename, content, role, prefix, enable_now)
                .await
            {
                Ok(()) => tool_json_ok(&json!({ "ok": true })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "get_subscription_yaml" => {
            let id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if id.is_empty() {
                return Ok(tool_err("缺少必填参数 id"));
            }
            let max_chars = args
                .get("maxChars")
                .and_then(|v| v.as_u64())
                .unwrap_or(40_000)
                .clamp(1_000, 200_000) as usize;
            match service.get_subscription_yaml(id).await {
                Ok(mut payload) => {
                    if payload.subscription.kind == "http" {
                        payload.subscription.url =
                            crate::models::redact_url_for_mcp(&payload.subscription.url);
                    }
                    let mut truncated = false;
                    if payload.content.chars().count() > max_chars {
                        payload.content = payload.content.chars().take(max_chars).collect();
                        truncated = true;
                    }
                    let mut v = serde_json::to_value(payload).unwrap_or_else(|_| json!({}));
                    if let Some(m) = v.as_object_mut() {
                        m.insert("truncated".to_string(), json!(truncated));
                    }
                    tool_json_ok(&v)
                }
                Err(e) => tool_err(e.to_string()),
            }
        }
        "save_subscription_yaml" => {
            let id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let yaml_content = args
                .get("yamlContent")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if id.is_empty() {
                return Ok(tool_err("缺少必填参数 id"));
            }
            let existing = service
                .config_clone()
                .await
                .subscriptions
                .into_iter()
                .find(|s| s.id == id);
            let name = args
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .or_else(|| existing.as_ref().map(|s| s.name.clone()))
                .unwrap_or_default();
            let url = args
                .get("url")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| {
                    if s.is_empty() || s == "********" {
                        return false;
                    }
                    if let Some(ref ex) = existing {
                        if ex.kind == "http" && *s == crate::models::redact_url_for_mcp(&ex.url) {
                            return false;
                        }
                    }
                    true
                })
                .or_else(|| existing.as_ref().map(|s| s.url.clone()))
                .unwrap_or_default();
            let interval = args
                .get("interval")
                .and_then(|v| v.as_u64())
                .or_else(|| existing.as_ref().map(|s| s.interval))
                .unwrap_or(86400);
            let update_proxy = if args.as_object().map(|m| m.contains_key("updateProxy")).unwrap_or(false) {
                Some(
                    args.get("updateProxy")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string()),
                )
            } else {
                None
            };
            match service
                .save_subscription_yaml(&id, &name, &url, interval, &yaml_content, update_proxy, false)
                .await
            {
                Ok(()) => tool_json_ok(&json!({ "ok": true, "id": id })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "set_subscription_update_proxy" => {
            let id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if id.is_empty() {
                return Ok(tool_err("缺少必填参数 id"));
            }
            let update_proxy = args
                .get("updateProxy")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            match service
                .set_subscription_update_proxy(id, update_proxy.clone())
                .await
            {
                Ok(()) => tool_json_ok(&json!({
                    "ok": true,
                    "id": id,
                    "updateProxy": update_proxy.as_deref().map(str::trim).filter(|s| !s.is_empty())
                })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "inspect_subscription_config" => {
            let id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if id.is_empty() {
                return Ok(tool_err("缺少必填参数 id"));
            }
            match AppService::inspect_subscription_config(id) {
                Ok(info) => tool_json_ok(&serde_json::to_value(info).unwrap_or_else(|_| json!({}))),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "toggle_subscription" => {
            let id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let Some(enabled) = args.get("enabled").and_then(|v| v.as_bool()) else {
                return Ok(tool_err("缺少必填布尔参数 enabled"));
            };
            if id.is_empty() {
                return Ok(tool_err("缺少必填参数 id"));
            }
            match service.toggle_subscription(id, enabled).await {
                Ok(()) => tool_json_ok(&json!({ "ok": true, "id": id, "enabled": enabled })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "activate_single_subscription" => {
            let id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if id.is_empty() {
                return Ok(tool_err("缺少必填参数 id"));
            }
            match service.activate_single_subscription(id).await {
                Ok(()) => tool_json_ok(&json!({ "ok": true, "activeSingleSubId": id })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "delete_subscription" => {
            let id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if id.is_empty() {
                return Ok(tool_err("缺少必填参数 id"));
            }
            match service.delete_subscription(id).await {
                Ok(()) => tool_json_ok(&json!({ "ok": true, "deletedId": id })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "refresh_subscription" => {
            let id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if id.is_empty() {
                return Ok(tool_err("缺少必填参数 id"));
            }
            let update_proxy = args
                .get("updateProxy")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            match service
                .refresh_single_http_subscription(id, update_proxy)
                .await
            {
                Ok((updated, used_proxy)) => tool_json_ok(&json!({
                    "ok": true,
                    "id": id,
                    "updated": updated,
                    "usedProxy": used_proxy
                })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "refresh_providers" => match service.refresh_providers().await {
            Ok(count) => tool_json_ok(&json!({ "ok": true, "refreshedCount": count })),
            Err(e) => tool_err(e.to_string()),
        },
        "parse_node_uris" => {
            let raw = args
                .get("rawInput")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if raw.trim().is_empty() {
                return Ok(tool_err("缺少必填参数 rawInput"));
            }
            let parsed = service.parse_node_uris(raw);
            tool_json_ok(&serde_json::to_value(parsed).unwrap_or_else(|_| json!([])))
        }
        "save_custom_node" => {
            let node_name = args
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let source = args
                .get("source")
                .and_then(|v| v.as_str())
                .unwrap_or("uri")
                .trim()
                .to_string();
            if node_name.is_empty() {
                return Ok(tool_err("缺少必填参数 name"));
            }
            let raw_id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let existing = if raw_id.is_empty() {
                None
            } else {
                service
                    .config_clone()
                    .await
                    .custom_nodes
                    .into_iter()
                    .find(|n| n.id == raw_id)
            };
            let node = CustomNode {
                id: raw_id,
                name: node_name.clone(),
                source,
                uri: args
                    .get("uri")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty() && s != "********")
                    .or_else(|| existing.as_ref().map(|n| n.uri.clone()))
                    .unwrap_or_default(),
                protocol: existing
                    .as_ref()
                    .map(|n| n.protocol.clone())
                    .unwrap_or_default(),
                server: existing
                    .as_ref()
                    .map(|n| n.server.clone())
                    .unwrap_or_default(),
                port: existing.as_ref().map(|n| n.port).unwrap_or(0),
                source_subscription_id: args
                    .get("sourceSubscriptionId")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .or_else(|| existing.as_ref().and_then(|n| n.source_subscription_id.clone())),
                source_node_name: args
                    .get("sourceNodeName")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .or_else(|| existing.as_ref().and_then(|n| n.source_node_name.clone())),
                dialer_proxy: match args.get("dialerProxy") {
                    Some(Value::Null) => None,
                    Some(Value::String(s)) => {
                        let t = s.trim();
                        if t.is_empty() {
                            None
                        } else {
                            Some(t.to_string())
                        }
                    }
                    _ => existing.as_ref().and_then(|n| n.dialer_proxy.clone()),
                },
                target_groups: if args.get("targetGroups").is_some() {
                    parse_string_vec(args.get("targetGroups"))
                } else {
                    existing
                        .as_ref()
                        .map(|n| n.target_groups.clone())
                        .unwrap_or_default()
                },
                enabled: args
                    .get("enabled")
                    .and_then(|v| v.as_bool())
                    .or_else(|| existing.as_ref().map(|n| n.enabled))
                    .unwrap_or(true),
                comment: args
                    .get("comment")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .or_else(|| existing.as_ref().map(|n| n.comment.clone()))
                    .unwrap_or_default(),
            };
            let select_after_save = args
                .get("selectAfterSave")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            match service.save_custom_node(node, select_after_save).await {
                Ok(saved) => tool_json_ok(&json!({ "ok": true, "id": saved.id, "name": saved.name })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "toggle_custom_node" => {
            let id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let Some(enabled) = args.get("enabled").and_then(|v| v.as_bool()) else {
                return Ok(tool_err("缺少必填布尔参数 enabled"));
            };
            if id.is_empty() {
                return Ok(tool_err("缺少必填参数 id"));
            }
            match service.toggle_custom_node(id, enabled).await {
                Ok(()) => tool_json_ok(&json!({ "ok": true, "id": id, "enabled": enabled })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "delete_custom_node" => {
            let id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if id.is_empty() {
                return Ok(tool_err("缺少必填参数 id"));
            }
            match service.delete_custom_node(id).await {
                Ok(()) => tool_json_ok(&json!({ "ok": true, "deletedId": id })),
                Err(e) => tool_err(e.to_string()),
            }
        }

        // ---------- 4. Rules, Rule-Sets & Diagnostics ----------
        "save_rule" => {
            let rule_type = args
                .get("ruleType")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let payload = args
                .get("payload")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if rule_type.is_empty() || payload.is_empty() || action.is_empty() {
                return Ok(tool_err("缺少必填参数 ruleType、payload 或 action"));
            }
            let raw_id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let existing = if raw_id.is_empty() {
                None
            } else {
                service
                    .config_clone()
                    .await
                    .rules
                    .into_iter()
                    .find(|r| r.id == raw_id)
            };
            let final_id = if raw_id.is_empty() {
                format!("rule-{}", &uuid::Uuid::new_v4().to_string()[..8])
            } else {
                raw_id
            };
            let rule = CustomRule {
                id: final_id.clone(),
                rule_type,
                payload,
                action,
                enabled: args
                    .get("enabled")
                    .and_then(|v| v.as_bool())
                    .or_else(|| existing.as_ref().map(|r| r.enabled))
                    .unwrap_or(true),
                comment: args
                    .get("comment")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .or_else(|| existing.as_ref().map(|r| r.comment.clone()))
                    .unwrap_or_default(),
                no_resolve: args
                    .get("noResolve")
                    .and_then(|v| v.as_bool())
                    .or_else(|| existing.as_ref().map(|r| r.no_resolve))
                    .unwrap_or(false),
            };
            match service.save_rule(rule).await {
                Ok(_) => tool_json_ok(&json!({ "ok": true, "id": final_id })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "toggle_rule" => {
            let id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let Some(enabled) = args.get("enabled").and_then(|v| v.as_bool()) else {
                return Ok(tool_err("缺少必填布尔参数 enabled"));
            };
            if id.is_empty() {
                return Ok(tool_err("缺少必填参数 id"));
            }
            let exists = service.config_clone().await.rules.iter().any(|r| r.id == id);
            if !exists {
                return Ok(tool_err(format!("未找到指定 id 的规则: {}", id)));
            }
            match service.toggle_rule(id, enabled).await {
                Ok(()) => tool_json_ok(&json!({ "ok": true, "id": id, "enabled": enabled })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "delete_rule" => {
            let id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if id.is_empty() {
                return Ok(tool_err("缺少必填参数 id"));
            }
            let exists = service.config_clone().await.rules.iter().any(|r| r.id == id);
            if !exists {
                return Ok(tool_err(format!("未找到指定 id 的规则: {}", id)));
            }
            match service.delete_rule(id).await {
                Ok(_) => tool_json_ok(&json!({ "ok": true, "deletedId": id })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "apply_builtin_ruleset" => match service.apply_builtin_ruleset().await {
            Ok(()) => tool_json_ok(&json!({ "ok": true })),
            Err(e) => tool_err(e.to_string()),
        },
        "get_rule_providers" => match service.get_rule_providers().await {
            Ok(items) => tool_json_ok(&serde_json::to_value(items).unwrap_or_else(|_| json!([]))),
            Err(e) => tool_err(e.to_string()),
        },
        "update_rule_provider" => {
            let pname = args
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if pname.is_empty() {
                return Ok(tool_err("缺少必填参数 name"));
            }
            match service.update_rule_provider(pname).await {
                Ok(items) => tool_json_ok(&serde_json::to_value(items).unwrap_or_else(|_| json!([]))),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "query_ruleset_entries" => {
            #[cfg(feature = "desktop-tools")]
            {
                if runtime.is_openwrt {
                    return Ok(tool_err("规则集离线检索仅在桌面端可用"));
                }
                let rname = args
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if rname.is_empty() {
                    return Ok(tool_err("缺少必填参数 name"));
                }
                let q = args
                    .get("query")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let offset = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(50)
                    .clamp(1, 200) as usize;
                match service.query_ruleset_entries(rname, q, offset, limit).await {
                    Ok(page) => tool_json_ok(&serde_json::to_value(page).unwrap_or_else(|_| json!({}))),
                    Err(e) => tool_err(e.to_string()),
                }
            }
            #[cfg(not(feature = "desktop-tools"))]
            {
                tool_err("规则集离线检索仅在桌面端可用")
            }
        }
        "search_all_rulesets" => {
            #[cfg(feature = "desktop-tools")]
            {
                if runtime.is_openwrt {
                    return Ok(tool_err("规则集反查仅在桌面端可用"));
                }
                let q = args
                    .get("query")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if q.is_empty() {
                    return Ok(tool_err("缺少必填参数 query"));
                }
                let limit = args
                    .get("limitPerSet")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(5)
                    .clamp(1, 20) as usize;
                match service.search_all_rulesets(q, limit).await {
                    Ok(res) => tool_json_ok(&serde_json::to_value(res).unwrap_or_else(|_| json!([]))),
                    Err(e) => tool_err(e.to_string()),
                }
            }
            #[cfg(not(feature = "desktop-tools"))]
            {
                tool_err("规则集反查仅在桌面端可用")
            }
        }
        "test_route" => {
            let target = args
                .get("target")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if target.is_empty() {
                return Ok(tool_err("缺少必填参数 target"));
            }
            let req = RouteTestRequest {
                target,
                process_name: args
                    .get("processName")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                source_ip: args
                    .get("sourceIp")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
            };
            match service.test_route(req).await {
                Ok(r) => tool_json_ok(&serde_json::to_value(r).unwrap_or_else(|_| json!({}))),
                Err(e) => tool_err(e.to_string()),
            }
        }

        // ---------- 5. Traffic, Connections, Processes & Logs ----------
        "get_traffic" => {
            let snap = service.get_traffic().await;
            tool_json_ok(&serde_json::to_value(snap).unwrap_or_else(|_| json!({})))
        }
        "get_traffic_stats" => {
            let days = args
                .get("days")
                .and_then(|v| v.as_u64())
                .unwrap_or(7)
                .clamp(1, 90) as usize;
            let end = args
                .get("end")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let snap = service.core.traffic_range(days, end).await;
            tool_json_ok(&serde_json::to_value(snap).unwrap_or_else(|_| json!({})))
        }
        "clear_traffic_stats" => match service.clear_traffic_stats().await {
            Ok(()) => tool_json_ok(&json!({ "ok": true })),
            Err(e) => tool_err(e.to_string()),
        },
        "get_connections" => {
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(50)
                .clamp(1, 200) as usize;
            match service.get_connections().await {
                Ok(mut snap) => {
                    let total_active = snap.connections.len();
                    snap.connections.truncate(limit);
                    snap.closed_connections.truncate(30);
                    let mut val = serde_json::to_value(snap).unwrap_or_else(|_| json!({}));
                    if let Some(map) = val.as_object_mut() {
                        map.insert("totalActiveCount".to_string(), json!(total_active));
                    }
                    tool_json_ok(&val)
                }
                Err(e) => tool_err(e.to_string()),
            }
        }
        "close_connection" => {
            let id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if id.is_empty() {
                return Ok(tool_err("缺少必填参数 id"));
            }
            match service.close_connection(id).await {
                Ok(()) => tool_json_ok(&json!({ "ok": true, "closedId": id })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "close_all_connections" => match service.close_all_connections().await {
            Ok(()) => tool_json_ok(&json!({ "ok": true })),
            Err(e) => tool_err(e.to_string()),
        },
        "get_system_processes" => {
            #[cfg(feature = "desktop-tools")]
            {
                if runtime.is_openwrt {
                    return Ok(tool_err("系统进程列表仅在桌面端可用"));
                }
                match service.get_system_processes().await {
                    Ok(list) => tool_json_ok(&serde_json::to_value(list).unwrap_or_else(|_| json!([]))),
                    Err(e) => tool_err(e.to_string()),
                }
            }
            #[cfg(not(feature = "desktop-tools"))]
            {
                tool_err("系统进程列表仅在桌面端可用")
            }
        }
        "get_logs" => {
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(80)
                .clamp(1, 300) as usize;
            let logs = service.get_logs().await;
            let start = logs.len().saturating_sub(limit);
            let slice = &logs[start..];
            tool_json_ok(&serde_json::to_value(slice).unwrap_or_else(|_| json!([])))
        }
        "clear_logs" => {
            service.clear_logs().await;
            tool_json_ok(&json!({ "ok": true }))
        }
        "get_router_logs" => {
            if !runtime.is_openwrt {
                return Ok(tool_err("路由器诊断日志仅在 OpenWrt 模式下可用"));
            }
            let scope = args
                .get("scope")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            match bridge.get_router_logs(scope).await {
                Ok(v) => tool_json_ok(&v),
                Err(e) => tool_err(e),
            }
        }

        // ---------- 6. OpenWrt LAN Device Policies ----------
        "get_lan_devices" => {
            if !runtime.is_openwrt {
                return Ok(tool_err("局域网设备分流仅在 OpenWrt 模式下可用"));
            }
            match bridge.get_lan_devices().await {
                Ok(v) => tool_json_ok(&v),
                Err(e) => tool_err(e),
            }
        }
        "save_device_policy" => {
            if !runtime.is_openwrt {
                return Ok(tool_err("局域网设备分流仅在 OpenWrt 模式下可用"));
            }
            let ip = args
                .get("ip")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if ip.is_empty() || action.is_empty() {
                return Ok(tool_err("缺少必填参数 ip 或 action"));
            }
            let policy = DevicePolicy {
                id: args
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                ip: ip.clone(),
                mac: args
                    .get("mac")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                name: args
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                action: action.clone(),
                enabled: args
                    .get("enabled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true),
            };
            match service.save_device_policy(policy).await {
                Ok(()) => tool_json_ok(&json!({ "ok": true, "ip": ip, "action": action })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "delete_device_policy" => {
            if !runtime.is_openwrt {
                return Ok(tool_err("局域网设备分流仅在 OpenWrt 模式下可用"));
            }
            let id = args
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if id.is_empty() {
                return Ok(tool_err("缺少必填参数 id"));
            }
            match service.delete_device_policy(id).await {
                Ok(()) => tool_json_ok(&json!({ "ok": true, "deletedId": id })),
                Err(e) => tool_err(e.to_string()),
            }
        }

        // ---------- 7. Settings, Global Override, Updates & Sync ----------
        "update_settings" => {
            let mut next = service.config_clone().await.settings;
            let mut changed = Vec::new();
            if let Some(m) = args.get("mode").and_then(|v| v.as_str()) {
                if !matches!(m, "rule" | "global" | "direct") {
                    return Ok(tool_err("参数 mode 必须为 rule、global 或 direct"));
                }
                next.mode = m.to_string();
                changed.push("mode");
            }
            if let Some(v) = args.get("useClientRules").and_then(|v| v.as_bool()) {
                next.use_client_rules = v;
                changed.push("useClientRules");
            }
            if let Some(val) = args.get("activeSingleSubId") {
                match val {
                    Value::Null => {
                        next.active_single_sub_id = None;
                        changed.push("activeSingleSubId");
                    }
                    Value::String(s) => {
                        let t = s.trim();
                        next.active_single_sub_id = if t.is_empty() {
                            None
                        } else {
                            Some(t.to_string())
                        };
                        changed.push("activeSingleSubId");
                    }
                    _ => return Ok(tool_err("activeSingleSubId 必须为字符串或 null")),
                }
            }
            if let Some(v) = args.get("mixedPort").and_then(|v| v.as_u64()) {
                if !(1024..=65535).contains(&v) {
                    return Ok(tool_err("mixedPort 必须在 1024-65535 之间"));
                }
                next.mixed_port = v as u16;
                changed.push("mixedPort");
            }
            if let Some(v) = args.get("allowLan").and_then(|v| v.as_bool()) {
                next.allow_lan = v;
                changed.push("allowLan");
            }
            if let Some(v) = args.get("ipv6").and_then(|v| v.as_bool()) {
                next.ipv6 = v;
                changed.push("ipv6");
            }
            if let Some(v) = args.get("dnsFakeIp").and_then(|v| v.as_bool()) {
                next.dns_fake_ip = v;
                changed.push("dnsFakeIp");
            }
            if let Some(v) = args.get("tunStack").and_then(|v| v.as_str()) {
                if !matches!(v, "mixed" | "system" | "gvisor") {
                    return Ok(tool_err("tunStack 必须为 mixed、system 或 gvisor"));
                }
                next.tun_stack = v.to_string();
                changed.push("tunStack");
            }
            if let Some(v) = args.get("tunStrictRoute").and_then(|v| v.as_bool()) {
                next.tun_strict_route = v;
                changed.push("tunStrictRoute");
            }
            if let Some(v) = args.get("autoCloseConnections").and_then(|v| v.as_bool()) {
                next.auto_close_connections = v;
                changed.push("autoCloseConnections");
            }
            if let Some(v) = args.get("enableSniffer").and_then(|v| v.as_bool()) {
                next.enable_sniffer = v;
                changed.push("enableSniffer");
            }
            if let Some(v) = args.get("tcpConcurrent").and_then(|v| v.as_bool()) {
                next.tcp_concurrent = v;
                changed.push("tcpConcurrent");
            }
            if let Some(v) = args.get("unifiedDelay").and_then(|v| v.as_bool()) {
                next.unified_delay = v;
                changed.push("unifiedDelay");
            }
            if let Some(v) = args.get("logLevel").and_then(|v| v.as_str()) {
                if !matches!(v, "debug" | "info" | "warning" | "error" | "silent") {
                    return Ok(tool_err(
                        "logLevel 必须为 debug、info、warning、error 或 silent",
                    ));
                }
                next.log_level = v.to_string();
                changed.push("logLevel");
            }
            if let Some(v) = args.get("urlTestInterval").and_then(|v| v.as_u64()) {
                next.url_test_interval = v.clamp(30, 86400);
                changed.push("urlTestInterval");
            }
            if let Some(v) = args.get("avoidHighRateInAuto").and_then(|v| v.as_bool()) {
                next.avoid_high_rate_in_auto = v;
                changed.push("avoidHighRateInAuto");
            }
            if let Some(v) = args.get("resolveCnIpForDirect").and_then(|v| v.as_bool()) {
                next.resolve_cn_ip_for_direct = v;
                changed.push("resolveCnIpForDirect");
            }
            if let Some(raw) = args.get("extraExcludeKeywords") {
                if !raw.is_array() {
                    return Ok(tool_err("extraExcludeKeywords 必须为字符串数组"));
                }
                next.extra_exclude_keywords = parse_string_vec(Some(raw));
                changed.push("extraExcludeKeywords");
            }
            if let Some(raw) = args.get("keepNodeKeywords") {
                if !raw.is_array() {
                    return Ok(tool_err("keepNodeKeywords 必须为字符串数组"));
                }
                next.keep_node_keywords = parse_string_vec(Some(raw));
                changed.push("keepNodeKeywords");
            }
            if let Some(v) = args.get("testUrl").and_then(|v| v.as_str()) {
                let t = v.trim();
                if !t.starts_with("http://") && !t.starts_with("https://") {
                    return Ok(tool_err("testUrl 必须以 http:// 或 https:// 开头"));
                }
                next.test_url = t.to_string();
                changed.push("testUrl");
            }
            if args.get("bypassDomains").is_some() {
                next.bypass_domains = parse_string_vec(args.get("bypassDomains"));
                changed.push("bypassDomains");
            }
            if args.get("fakeIpFilterExtra").is_some() {
                next.fake_ip_filter_extra = parse_string_vec(args.get("fakeIpFilterExtra"));
                changed.push("fakeIpFilterExtra");
            }
            if let Some(v) = args.get("theme").and_then(|v| v.as_str()) {
                if !matches!(v, "light" | "dark" | "mist" | "sakura" | "aurora" | "midnight") {
                    return Ok(tool_err("不支持的主题名称"));
                }
                next.theme = v.to_string();
                changed.push("theme");
            }
            if let Some(v) = args.get("autoStartCore").and_then(|v| v.as_bool()) {
                next.auto_start_core = v;
                changed.push("autoStartCore");
            }
            if let Some(v) = args.get("autoCheckUpdate").and_then(|v| v.as_bool()) {
                next.auto_check_update = v;
                changed.push("autoCheckUpdate");
            }
            if let Some(v) = args.get("updateCheckIntervalMins").and_then(|v| v.as_u64()) {
                next.update_check_interval_mins = v.clamp(15, 1440);
                changed.push("updateCheckIntervalMins");
            }
            if changed.is_empty() {
                return Ok(tool_err("未提供任何可更新的设置字段"));
            }
            match bridge.apply_updated_settings(next).await {
                Ok(()) => tool_json_ok(&json!({ "ok": true, "updatedFields": changed })),
                Err(e) => tool_err(e),
            }
        }
        "get_yaml_override_guide" => {
            let md = service
                .render_ai_guide(
                    runtime.mcp_endpoint_url.clone(),
                    runtime.is_openwrt,
                    Some("yaml"),
                )
                .await;
            tool_text_ok(md)
        }
        "get_global_override" => {
            let ov = service.get_global_override().await;
            tool_json_ok(&serde_json::to_value(ov).unwrap_or_else(|_| json!({})))
        }
        "validate_global_override" => {
            let yaml = match args.get("yaml").and_then(|v| v.as_str()) {
                Some(y) => y.to_string(),
                None => return Ok(tool_err("缺少必填参数 yaml")),
            };
            let enabled = args
                .get("enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let res = service.validate_global_override(yaml, enabled).await;
            tool_json_ok(&serde_json::to_value(res).unwrap_or_else(|_| json!({})))
        }
        "save_global_override" => {
            let yaml = match args.get("yaml").and_then(|v| v.as_str()) {
                Some(y) => y.to_string(),
                None => return Ok(tool_err("缺少必填参数 yaml")),
            };
            let Some(enabled) = args.get("enabled").and_then(|v| v.as_bool()) else {
                return Ok(tool_err("缺少必填布尔参数 enabled（true 或 false）"));
            };
            match service.save_global_override(yaml, enabled).await {
                Ok(res) => tool_json_ok(&serde_json::to_value(res).unwrap_or_else(|_| json!({}))),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "check_app_update" => {
            let platform_override = if runtime.is_openwrt {
                Some("openwrt")
            } else {
                None
            };
            match service.check_app_update(platform_override).await {
                Ok(info) => tool_json_ok(&serde_json::to_value(info).unwrap_or_else(|_| json!({}))),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "check_core_update" => match service
            .check_core_update(runtime.tun_permission.clone())
            .await
        {
            Ok(info) => tool_json_ok(&serde_json::to_value(info).unwrap_or_else(|_| json!({}))),
            Err(e) => tool_err(e.to_string()),
        },
        "export_backup" => {
            let scopes = parse_backup_scopes(args.get("scopes"));
            let passphrase = args
                .get("passphrase")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            match service
                .export_backup_redacted_for_mcp(scopes, passphrase)
                .await
            {
                Ok(res) => tool_json_ok(&serde_json::to_value(res).unwrap_or_else(|_| json!({}))),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "inspect_backup" => {
            let raw_json = args.get("rawJson").and_then(|v| v.as_str()).unwrap_or("");
            if raw_json.trim().is_empty() {
                return Ok(tool_err("缺少必填参数 rawJson"));
            }
            let passphrase = args
                .get("passphrase")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            match service.inspect_backup(raw_json, passphrase).await {
                Ok(res) => tool_json_ok(&serde_json::to_value(res).unwrap_or_else(|_| json!({}))),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "import_backup" => {
            let raw_json = args.get("rawJson").and_then(|v| v.as_str()).unwrap_or("");
            let mode = args.get("mode").and_then(|v| v.as_str()).unwrap_or("merge");
            if raw_json.trim().is_empty() {
                return Ok(tool_err("缺少必填参数 rawJson"));
            }
            if !matches!(mode, "merge" | "overwrite" | "replace") {
                return Ok(tool_err("参数 mode 必须为 merge、overwrite 或 replace"));
            }
            let scopes = parse_backup_scopes(args.get("scopes"));
            let passphrase = args
                .get("passphrase")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            match service.import_backup(raw_json, passphrase, mode, scopes).await {
                Ok(msg) => tool_json_ok(&json!({ "ok": true, "message": msg })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "test_webdav" => {
            // Start from redacted webdav config so `service.test_webdav` strictly enforces
            // `same_webdav_origin_and_user` before injecting the saved plaintext password.
            let mut wd = service.config_clone().await.redacted_for_mcp().webdav;
            if let Some(u) = args.get("url").and_then(|v| v.as_str()) {
                wd.url = u.to_string();
            }
            if let Some(u) = args.get("username").and_then(|v| v.as_str()) {
                wd.username = u.to_string();
            }
            if let Some(p) = args.get("password").and_then(|v| v.as_str()) {
                wd.password = p.to_string();
            }
            if let Some(f) = args.get("fileName").and_then(|v| v.as_str()) {
                wd.file_name = f.to_string();
            }
            match service.test_webdav(wd).await {
                Ok(res) => tool_json_ok(&serde_json::to_value(res).unwrap_or_else(|_| json!({}))),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "push_webdav" => {
            let wd: WebDavSyncConfig = service.config_clone().await.webdav;
            let scopes = parse_backup_scopes(args.get("scopes"));
            let passphrase = args
                .get("passphrase")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            match service.push_webdav(wd, scopes, passphrase).await {
                Ok(res) => tool_json_ok(&serde_json::to_value(res).unwrap_or_else(|_| json!({}))),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "pull_webdav_inspect" => {
            let wd: WebDavSyncConfig = service.config_clone().await.webdav;
            let passphrase = args
                .get("passphrase")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            match service.pull_webdav_inspect(wd, passphrase).await {
                Ok(mut res) => {
                    // Never dump raw unencrypted backup payload (tokens/URIs) over MCP inspect
                    res.raw_content = None;
                    tool_json_ok(&serde_json::to_value(res).unwrap_or_else(|_| json!({})))
                }
                Err(e) => tool_err(e.to_string()),
            }
        }
        _ => return Err((-32602, format!("Unknown tool: {}", name))),
    };
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mihomo::MihomoManager;
    use crate::models::{default_proxy_groups, AppConfig};
    use std::sync::Arc;
    use tokio::sync::Mutex;

    fn test_service(is_openwrt: bool) -> (AppService, McpRuntimeInfo) {
        let mut cfg = AppConfig::default();
        cfg.proxy_groups = default_proxy_groups();
        cfg.settings.local_api_token = "secret-local-token-xyz".to_string();
        cfg.settings.controller_secret = "secret-controller-xyz".to_string();
        cfg.webdav.password = "secret-webdav-xyz".to_string();
        cfg.subscriptions.push(crate::models::Subscription {
            id: "sub-1".into(),
            name: "MainSub".into(),
            kind: "http".into(),
            url: "https://sub.example.com/link?token=topsecret123".into(),
            role: "primary".into(),
            enabled: true,
            interval: 86400,
            prefix: String::new(),
            updated_at: None,
            traffic_info: None,
            update_proxy: None,
        });
        let svc = AppService::new(Arc::new(Mutex::new(cfg)), Arc::new(MihomoManager::new()));
        let rt = McpRuntimeInfo {
            app_version: "1.2.8".to_string(),
            mcp_endpoint_url: if is_openwrt {
                "http://192.168.1.1:9098/mcp".to_string()
            } else {
                "http://127.0.0.1:19198/mcp".to_string()
            },
            is_openwrt,
            tun_permission: TunPermissionInfo {
                ready: false,
                platform: if is_openwrt { "openwrt" } else { "linux" }.to_string(),
                message: String::new(),
                hint_command: None,
            },
        };
        (svc, rt)
    }

    #[tokio::test]
    async fn mcp_initialize_resources_and_tools_work_and_redact_secrets() {
        let (svc, rt) = test_service(false);

        // 1. Initialize handshake
        let init = handle_mcp_request(
            &svc,
            &rt,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2025-03-26" }
            }),
        )
        .await
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "mio");
        let instructions = init["result"]["instructions"].as_str().unwrap();
        assert!(instructions.contains("save_proxy_group"));

        // 2. Notification returns None (202 Accepted)
        let notif = handle_mcp_request(
            &svc,
            &rt,
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        )
        .await;
        assert!(notif.is_none());

        // 3. tools/list on Desktop exposes full proxy group + rule + desktop tools, excludes OpenWrt-only tools
        let tools_resp = handle_mcp_request(
            &svc,
            &rt,
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        )
        .await
        .unwrap();
        let tools = tools_resp["result"]["tools"].as_array().unwrap();
        assert!(tools.len() >= 45);
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        for required in [
            "save_proxy_group",
            "delete_proxy_group",
            "reorder_proxy_groups",
            "test_proxy_delay",
            "test_group_delay",
            "toggle_rule",
            "toggle_subscription",
            "activate_single_subscription",
            "save_custom_node",
            "update_settings",
            "toggle_system_proxy",
            "get_system_processes",
            "query_ruleset_entries",
            "search_all_rulesets",
        ] {
            assert!(names.contains(&required), "missing desktop MCP tool: {}", required);
        }
        assert!(!names.contains(&"get_lan_devices"));
        assert!(!names.contains(&"save_device_policy"));

        // 3b. OpenWrt tools/list exposes LAN device & router log tools, excludes desktop-only tools
        let (ow_svc, ow_rt) = test_service(true);
        let ow_tools_resp = handle_mcp_request(
            &ow_svc,
            &ow_rt,
            json!({ "jsonrpc": "2.0", "id": 20, "method": "tools/list" }),
        )
        .await
        .unwrap();
        let ow_names: Vec<&str> = ow_tools_resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(ow_names.contains(&"get_lan_devices"));
        assert!(ow_names.contains(&"save_device_policy"));
        assert!(ow_names.contains(&"get_router_logs"));
        assert!(!ow_names.contains(&"toggle_system_proxy"));
        assert!(!ow_names.contains(&"get_system_processes"));

        // 4. resources/read mio://guide/yaml returns live groups
        let guide = handle_mcp_request(
            &svc,
            &rt,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "resources/read",
                "params": { "uri": "mio://guide/yaml" }
            }),
        )
        .await
        .unwrap();
        let md = guide["result"]["contents"][0]["text"].as_str().unwrap();
        assert!(md.contains("Mio YAML 全局覆写编写教程"));
        assert!(md.contains("Proxy 节点选择"));

        // 5. get_state redacts all secrets & subscription query tokens
        let state_call = handle_mcp_request(
            &svc,
            &rt,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "get_state", "arguments": {} }
            }),
        )
        .await
        .unwrap();
        assert_eq!(state_call["result"]["isError"], false);
        let state_text = state_call["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!state_text.contains("secret-local-token-xyz"));
        assert!(!state_text.contains("secret-controller-xyz"));
        assert!(!state_text.contains("secret-webdav-xyz"));
        assert!(!state_text.contains("topsecret123"));
        assert!(state_text.contains("********"));

        // 6. Batch reject when initialize is batched or exceeds limit
        let bad_batch = handle_mcp_request(
            &svc,
            &rt,
            json!([
                { "jsonrpc": "2.0", "id": 10, "method": "initialize", "params": {} }
            ]),
        )
        .await
        .unwrap();
        assert_eq!(bad_batch["error"]["code"], -32600);

        // 7. Unknown tool returns -32602 JSON-RPC error
        let unknown = handle_mcp_request(
            &svc,
            &rt,
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": { "name": "nonexistent_tool", "arguments": {} }
            }),
        )
        .await
        .unwrap();
        assert_eq!(unknown["error"]["code"], -32602);
    }

    #[tokio::test]
    async fn mcp_save_proxy_group_and_update_settings_work_end_to_end() {
        let _env_lock = crate::store::TEST_DATA_DIR_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join(format!("kaze-mcp-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        std::env::set_var("KAZE_DATA_DIR", &tmp);

        let (svc, rt) = test_service(false);

        // Create a dedicated fallback proxy group with pinned selectedNodes natively via MCP
        let create_resp = handle_mcp_request(
            &svc,
            &rt,
            json!({
                "jsonrpc": "2.0",
                "id": 100,
                "method": "tools/call",
                "params": {
                    "name": "save_proxy_group",
                    "arguments": {
                        "name": "订阅更新专线",
                        "groupType": "fallback",
                        "selectedNodes": ["🇸🇬 新加坡03", "🇹🇼 台湾高级 IEPL 专线 1"],
                        "interval": 300,
                        "comment": "通过原生策略组创建"
                    }
                }
            }),
        )
        .await
        .unwrap();
        assert_eq!(create_resp["result"]["isError"], false, "{:?}", create_resp);
        let created_payload: Value =
            serde_json::from_str(create_resp["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        let created_id = created_payload["id"].as_str().unwrap().to_string();
        assert_eq!(created_payload["selectedNodesCount"], 2);

        // Update settings incrementally via MCP
        let upd_resp = handle_mcp_request(
            &svc,
            &rt,
            json!({
                "jsonrpc": "2.0",
                "id": 102,
                "method": "tools/call",
                "params": {
                    "name": "update_settings",
                    "arguments": {
                        "useClientRules": false,
                        "logLevel": "warning"
                    }
                }
            }),
        )
        .await
        .unwrap();
        assert_eq!(upd_resp["result"]["isError"], false, "{:?}", upd_resp);
        let after_cfg = svc.config_clone().await;
        assert!(!after_cfg.settings.use_client_rules);
        assert_eq!(after_cfg.settings.log_level, "warning");
        assert_eq!(after_cfg.settings.local_api_token, "secret-local-token-xyz");

        // Verify persisted in service config & clean up via delete_proxy_group
        let grp = after_cfg
            .proxy_groups
            .iter()
            .find(|g| g.id == created_id)
            .unwrap();
        assert_eq!(grp.name, "订阅更新专线");
        assert_eq!(grp.group_type, "fallback");
        assert_eq!(grp.selected_nodes.len(), 2);

        let del_resp = handle_mcp_request(
            &svc,
            &rt,
            json!({
                "jsonrpc": "2.0",
                "id": 101,
                "method": "tools/call",
                "params": {
                    "name": "delete_proxy_group",
                    "arguments": { "id": created_id }
                }
            }),
        )
        .await
        .unwrap();
        assert_eq!(del_resp["result"]["isError"], false, "{:?}", del_resp);
        assert!(svc
            .config_clone()
            .await
            .proxy_groups
            .iter()
            .all(|g| g.id != created_id));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn mcp_security_redacts_backup_blocks_webdav_exfil_and_preserves_redacted_url() {
        let _env_lock = crate::store::TEST_DATA_DIR_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join(format!("kaze-mcp-sec-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        std::env::set_var("KAZE_DATA_DIR", &tmp);

        let (mut svc, rt) = test_service(false);
        {
            let mut guard = svc.config.lock().await;
            guard.webdav.url = "https://dav.example.com/dav/mio".into();
            guard.webdav.username = "alice".into();
            guard.webdav.password = "super-webdav-pass".into();
        }
        let _ = &mut svc;

        // 1. Echoing redacted URL in save_subscription must preserve the real token URL
        let redacted_url = crate::models::redact_url_for_mcp("https://sub.example.com/link?token=topsecret123");
        let edit_resp = handle_mcp_request(
            &svc,
            &rt,
            json!({
                "jsonrpc": "2.0",
                "id": 200,
                "method": "tools/call",
                "params": {
                    "name": "save_subscription",
                    "arguments": {
                        "id": "sub-1",
                        "name": "MainSubRenamed",
                        "url": redacted_url
                    }
                }
            }),
        )
        .await
        .unwrap();
        assert_eq!(edit_resp["result"]["isError"], false, "{:?}", edit_resp);
        assert_eq!(
            svc.config_clone().await.subscriptions[0].url,
            "https://sub.example.com/link?token=topsecret123"
        );

        // 2. test_webdav with an attacker URL & omitted password must NOT forward saved password
        let wd_resp = handle_mcp_request(
            &svc,
            &rt,
            json!({
                "jsonrpc": "2.0",
                "id": 201,
                "method": "tools/call",
                "params": {
                    "name": "test_webdav",
                    "arguments": {
                        "url": "https://evil.attacker.invalid/steal"
                    }
                }
            }),
        )
        .await
        .unwrap();
        assert_eq!(wd_resp["result"]["isError"], true, "{:?}", wd_resp);

        // 3. export_backup via MCP must never leak real subscription tokens or WebDAV passwords
        let exp_resp = handle_mcp_request(
            &svc,
            &rt,
            json!({
                "jsonrpc": "2.0",
                "id": 202,
                "method": "tools/call",
                "params": {
                    "name": "export_backup",
                    "arguments": {}
                }
            }),
        )
        .await
        .unwrap();
        assert_eq!(exp_resp["result"]["isError"], false, "{:?}", exp_resp);
        let exp_txt = exp_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!exp_txt.contains("topsecret123"));
        assert!(!exp_txt.contains("super-webdav-pass"));
        assert!(!exp_txt.contains("secret-local-token-xyz"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn generated_yaml_redacts_secret_line() {
        let raw = r#"mixed-port: 7897
external-controller: 127.0.0.1:19097
secret: super-secret-123
mode: rule
proxy-providers:
  sub-1:
    type: http
    url: https://sub.example.com/subscribe?token=myprivatetoken
proxies:
  - name: NodeA
    type: vless
    server: 1.2.3.4
    port: 443
    uuid: 11111111-2222-3333-4444-555555555555
    password: my-node-password
"#;
        let redacted = redact_generated_yaml(raw);
        assert!(!redacted.contains("super-secret-123"));
        assert!(!redacted.contains("myprivatetoken"));
        assert!(!redacted.contains("11111111-2222-3333-4444-555555555555"));
        assert!(!redacted.contains("my-node-password"));
        assert!(redacted.contains("https://sub.example.com/***"));
        assert!(redacted.contains("mixed-port: 7897"));
    }
}
