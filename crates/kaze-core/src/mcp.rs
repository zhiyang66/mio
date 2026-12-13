use crate::models::{CustomRule, RouteTestRequest, TunPermissionInfo};
use crate::service::AppService;
use serde_json::{json, Value};

pub const MCP_PROTOCOL_LATEST: &str = "2025-03-26";
pub const MCP_PROTOCOL_COMPAT: &str = "2024-11-05";
pub const MCP_MAX_BATCH_SIZE: usize = 32;

#[derive(Debug, Clone)]
pub struct McpRuntimeInfo {
    pub app_version: String,
    pub api_base_url: String,
    pub is_openwrt: bool,
    pub tun_permission: TunPermissionInfo,
}

/// Checks whether an MCP payload invokes `get_state` or reads `mio://state`, allowing HTTP
/// handlers to avoid expensive blocking OS TUN-permission probes on unrelated MCP calls.
pub fn mcp_payload_needs_tun_permission(payload: &Value) -> bool {
    match payload {
        Value::Array(items) => items.iter().any(mcp_payload_needs_tun_permission),
        Value::Object(obj) => {
            let method = obj.get("method").and_then(|m| m.as_str()).unwrap_or("");
            let params = obj.get("params");
            if method == "tools/call" {
                return params
                    .and_then(|p| p.get("name"))
                    .and_then(|v| v.as_str())
                    == Some("get_state");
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

/// Handles an MCP JSON-RPC 2.0 request, notification, or batch array over Streamable HTTP (`POST /mcp`).
/// Returns `None` when all items are notifications (no `id`), which the HTTP layer should answer with `202 Accepted`.
pub async fn handle_mcp_request(
    service: &AppService,
    runtime: &McpRuntimeInfo,
    payload: Value,
) -> Option<Value> {
    if let Value::Array(items) = payload {
        if items.is_empty() {
            return Some(jsonrpc_err(Value::Null, -32600, "Invalid Request: empty batch"));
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
            if let Some(resp) = handle_single_mcp_object(service, runtime, item).await {
                responses.push(resp);
            }
        }
        return if responses.is_empty() {
            None
        } else {
            Some(Value::Array(responses))
        };
    }
    handle_single_mcp_object(service, runtime, payload).await
}

async fn handle_single_mcp_object(
    service: &AppService,
    runtime: &McpRuntimeInfo,
    payload: Value,
) -> Option<Value> {
    let Some(obj) = payload.as_object() else {
        return Some(jsonrpc_err(Value::Null, -32600, "Invalid Request: expected JSON object"));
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

    // Notifications (no `id` field) do not produce JSON-RPC response envelopes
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
                    "instructions": "Mio Mihomo proxy control server. Before modifying YAML global overrides, always read resource `mio://guide/yaml` (or call `get_yaml_override_guide`), fetch current content via `get_global_override`, validate with `validate_global_override`, and only then call `save_global_override`."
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
        "tools/list" => Some(jsonrpc_ok(req_id, json!({ "tools": list_tools() }))),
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
            match call_tool(service, runtime, name, args).await {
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

fn list_resources() -> Value {
    json!([
        {
            "uri": "mio://guide/yaml",
            "name": "Mio YAML 全局覆写编写教程",
            "description": "Mio YAML 全局覆写深度合并规则、7 个列表操作符、受保护字段、当前实例可用策略组与常用示例（修改覆写前必读）",
            "mimeType": "text/markdown"
        },
        {
            "uri": "mio://guide/full",
            "name": "Mio 完整实时 AI 操作手册",
            "description": "当前运行中 Mio 实例的完整操作指南，包含端口、模式、可用策略组、REST API 与 YAML 覆写规范",
            "mimeType": "text/markdown"
        },
        {
            "uri": "mio://state",
            "name": "Mio 当前脱敏运行状态",
            "description": "当前配置、内核运行状态、订阅与策略组快照（敏感密钥已脱敏）",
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
                    runtime.api_base_url.clone(),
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
                .render_ai_guide(runtime.api_base_url.clone(), runtime.is_openwrt, None)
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

fn list_tools() -> Value {
    json!([
        {
            "name": "get_state",
            "description": "获取 Mio 当前脱敏运行状态（内核运行情况、代理模式、订阅、策略组、自定义规则与设置）",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "get_proxies",
            "description": "获取所有策略组、当前选中节点及各节点延迟状态",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "get_connections",
            "description": "获取当前活跃连接快照与本次会话总流量",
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
        },
        {
            "name": "get_traffic_stats",
            "description": "获取近 7 天或 30 天历史流量统计、每日趋势及 Top 应用/设备与 Top 节点排行",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "days": {
                        "type": "integer",
                        "description": "统计天数（1-30，默认 7）",
                        "minimum": 1,
                        "maximum": 30
                    }
                },
                "additionalProperties": false
            }
        },
        {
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
        },
        {
            "name": "test_route",
            "description": "模拟指定域名或 IP 的路由分流匹配过程，返回命中的阶段、规则与最终出站链路",
            "inputSchema": {
                "type": "object",
                "required": ["target"],
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "目标域名或 IP（如 chatgpt.com、1.1.1.1）"
                    },
                    "processName": {
                        "type": "string",
                        "description": "可选：发起连接的进程名（桌面端）"
                    },
                    "sourceIp": {
                        "type": "string",
                        "description": "可选：局域网源设备 IP（OpenWrt 设备分流模拟）"
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "probe_node_exit",
            "description": "探测指定单个节点的出口 IP、地理归属与 AI/流媒体解锁状态",
            "inputSchema": {
                "type": "object",
                "required": ["nodeName"],
                "properties": {
                    "nodeName": {
                        "type": "string",
                        "description": "节点准确名称（来自 get_proxies）"
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "get_yaml_override_guide",
            "description": "读取 Mio YAML 全局覆写完整编写教程（含当前实例可用策略组、7 个专用列表操作符、受保护字段与常用示例）",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "get_global_override",
            "description": "读取当前已保存的 YAML 全局覆写配置（enabled 开关与 yaml 内容）",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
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
        },
        {
            "name": "save_global_override",
            "description": "保存 YAML 全局覆写并热重载 Mihomo 内核（请先调用 get_global_override 合并并通过 validate_global_override 预检）",
            "inputSchema": {
                "type": "object",
                "required": ["yaml", "enabled"],
                "properties": {
                    "yaml": { "type": "string", "description": "完整的覆写 YAML 文本" },
                    "enabled": { "type": "boolean", "description": "是否开启全局覆写" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "set_mode",
            "description": "切换代理运行模式（rule / global / direct）",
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
        },
        {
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
        },
        {
            "name": "save_rule",
            "description": "新增或更新一条高优先级自定义分流规则并持久化热重载",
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
                    "payload": { "type": "string", "description": "匹配值（如 openai.com、192.168.1.0/24）" },
                    "action": { "type": "string", "description": "目标策略组名、DIRECT 或 REJECT" },
                    "comment": { "type": "string", "description": "可选备注" },
                    "enabled": { "type": "boolean", "description": "是否启用（默认 true）" },
                    "noResolve": { "type": "boolean", "description": "IP 类规则是否跳过 DNS 解析（默认 false）" }
                },
                "additionalProperties": false
            }
        },
        {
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
        }
    ])
}

async fn call_tool(
    service: &AppService,
    runtime: &McpRuntimeInfo,
    name: &str,
    args: Value,
) -> Result<Value, (i64, String)> {
    let out = match name {
        "get_state" => {
            let mut snap = service.snapshot(runtime.tun_permission.clone()).await;
            snap.config = snap.config.redacted_for_mcp();
            tool_json_ok(&serde_json::to_value(snap).unwrap_or_else(|_| json!({})))
        }
        "get_proxies" => match service.get_proxies().await {
            Ok(p) => tool_json_ok(&serde_json::to_value(p).unwrap_or_else(|_| json!({}))),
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
                    snap.closed_connections.truncate(20);
                    let mut val = serde_json::to_value(snap).unwrap_or_else(|_| json!({}));
                    if let Some(map) = val.as_object_mut() {
                        map.insert("totalActiveCount".to_string(), json!(total_active));
                    }
                    tool_json_ok(&val)
                }
                Err(e) => tool_err(e.to_string()),
            }
        }
        "get_traffic_stats" => {
            let days = args
                .get("days")
                .and_then(|v| v.as_u64())
                .unwrap_or(7)
                .clamp(1, 30) as usize;
            let snap = service.get_traffic_stats(days).await;
            tool_json_ok(&serde_json::to_value(snap).unwrap_or_else(|_| json!({})))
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
        "get_yaml_override_guide" => {
            let md = service
                .render_ai_guide(
                    runtime.api_base_url.clone(),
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
            let enabled = args.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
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
        "set_mode" => {
            let mode = args.get("mode").and_then(|v| v.as_str()).unwrap_or("").trim();
            if !matches!(mode, "rule" | "global" | "direct") {
                return Ok(tool_err("参数 mode 必须为 rule、global 或 direct"));
            }
            match service.set_mode(mode).await {
                Ok(_) => tool_json_ok(&json!({ "ok": true, "mode": mode })),
                Err(e) => tool_err(e.to_string()),
            }
        }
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
                enabled: args.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
                comment: args
                    .get("comment")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                no_resolve: args
                    .get("noResolve")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            };
            match service.save_rule(rule).await {
                Ok(_) => tool_json_ok(&json!({ "ok": true, "id": final_id })),
                Err(e) => tool_err(e.to_string()),
            }
        }
        "delete_rule" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
            if id.is_empty() {
                return Ok(tool_err("缺少必填参数 id"));
            }
            let exists = service
                .config_clone()
                .await
                .rules
                .iter()
                .any(|r| r.id == id);
            if !exists {
                return Ok(tool_err(format!("未找到指定 id 的规则: {}", id)));
            }
            match service.delete_rule(id).await {
                Ok(_) => tool_json_ok(&json!({ "ok": true, "deletedId": id })),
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

    fn test_service() -> (AppService, McpRuntimeInfo) {
        let mut cfg = AppConfig::default();
        cfg.webdav.password = "secret-dav".to_string();
        cfg.settings.local_api_token = "secret-token".to_string();
        cfg.settings.controller_secret = "secret-ctrl".to_string();
        cfg.subscriptions.push(crate::models::Subscription {
            id: "sub-1".into(),
            name: "测试机场".into(),
            kind: "http".into(),
            url: "https://provider.example.com/sub?token=supersecret123".into(),
            role: "primary".into(),
            enabled: true,
            interval: 3600,
            prefix: String::new(),
            updated_at: None,
            traffic_info: None,
        });
        cfg.proxy_groups = default_proxy_groups();
        let service = AppService::new(Arc::new(Mutex::new(cfg)), Arc::new(MihomoManager::new()));
        let rt = McpRuntimeInfo {
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            api_base_url: "http://127.0.0.1:19198/api".to_string(),
            is_openwrt: false,
            tun_permission: TunPermissionInfo {
                ready: true,
                platform: "linux".to_string(),
                message: "ready".to_string(),
                hint_command: None,
            },
        };
        (service, rt)
    }

    #[tokio::test]
    async fn mcp_initialize_resources_and_tools_work_and_redact_secrets() {
        let (svc, rt) = test_service();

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
        assert_eq!(init["result"]["serverInfo"]["name"], "mio");
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");

        // Notification returns None
        let notif = handle_mcp_request(
            &svc,
            &rt,
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        )
        .await;
        assert!(notif.is_none());

        // Read YAML tutorial resource
        let yaml_res = handle_mcp_request(
            &svc,
            &rt,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "resources/read",
                "params": { "uri": "mio://guide/yaml" }
            }),
        )
        .await
        .unwrap();
        let text = yaml_res["result"]["contents"][0]["text"].as_str().unwrap();
        assert!(text.contains("Mio YAML 全局覆写编写教程"));
        assert!(text.contains("prepend-rules"));

        // Call get_state tool and ensure secret redaction
        let state_res = handle_mcp_request(
            &svc,
            &rt,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "get_state", "arguments": {} }
            }),
        )
        .await
        .unwrap();
        assert_eq!(state_res["result"]["isError"], false);
        let body_str = state_res["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!body_str.contains("secret-dav"));
        assert!(!body_str.contains("secret-token"));
        assert!(!body_str.contains("secret-ctrl"));
        assert!(!body_str.contains("supersecret123"));
        assert!(body_str.contains("********"));

        // Invalid mode must error instead of coercing to rule
        let bad_mode = handle_mcp_request(
            &svc,
            &rt,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "set_mode", "arguments": { "mode": "Direct" } }
            }),
        )
        .await
        .unwrap();
        assert_eq!(bad_mode["result"]["isError"], true);

        // Unknown tool must return JSON-RPC -32602
        let unknown = handle_mcp_request(
            &svc,
            &rt,
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": "does_not_exist", "arguments": {} }
            }),
        )
        .await
        .unwrap();
        assert_eq!(unknown["error"]["code"], -32602);
    }
}
