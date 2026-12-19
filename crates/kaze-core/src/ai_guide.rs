use crate::models::AppConfig;

#[derive(Debug, Clone)]
pub struct AiGuideRuntimeContext {
    pub platform: String,
    pub app_version: String,
    pub core_version: Option<String>,
    pub core_running: bool,
    pub api_base_url: String,
    pub active_groups: Vec<String>,
    pub is_openwrt: bool,
}

/// Renders the standalone Markdown tutorial for Mio's Global YAML Override engine.
/// Tailor-made for both AI agents and power users, injected with the instance's active proxy groups.
pub fn render_yaml_override_guide(cfg: &AppConfig, active_groups: &[String]) -> String {
    let example_group = active_groups
        .iter()
        .find(|g| g.contains("AI"))
        .or_else(|| active_groups.iter().find(|g| g.contains("Proxy") || g.contains("代理")))
        .or_else(|| active_groups.first())
        .map(|s| s.as_str())
        .unwrap_or("Proxy 节点选择");

    let groups_line = if active_groups.is_empty() {
        "（当前暂无自定义策略组，可用内建策略：`DIRECT`、`REJECT`）".to_string()
    } else {
        active_groups
            .iter()
            .map(|g| format!("`{}`", g))
            .collect::<Vec<_>>()
            .join("、")
    };

    let override_state = if cfg.global_override.enabled {
        let lines = cfg
            .global_override
            .yaml
            .lines()
            .filter(|l| !l.trim().is_empty())
            .count();
        format!("已开启（当前 {} 行有效覆写）", lines)
    } else {
        "未开启".to_string()
    };

    format!(
        r#"## Mio YAML 全局覆写编写教程

> **当前覆写状态**：{override_state}
> **当前实例可用策略组**：{groups_line}（以及内建目标 `DIRECT`、`REJECT`）

### 1. 何时该用全局覆写（必读）
- **优先使用原生 MCP 工具**：建/改策略分组（含指定节点与 `fallback`/`url-test` 专线）请直接调用 `save_proxy_group`；加减分流规则用 `save_rule` / `toggle_rule`；加独立或链式节点用 `save_custom_node`；改设置用 `update_settings`。
- **仅在原生能力未覆盖的底层 Mihomo 特性**（如自定义 `dns`、`sniffer`、`hosts`、`experimental`、`AND/OR` 复合规则、自定义 `tun.mtu`）时再使用「YAML 全局覆写」。
- **绝对不要直接手改 `runtime/config.yaml`**：该文件每次重载都会被 Mio 重新生成；所有持久定制都应通过 MCP 工具写入 `config.json`。

### 2. 工作原理与生效顺序
Mio 每次生成 `runtime/config.yaml` 时（无论处于 **多合一合并模式** 还是 **单订阅模式**），都会在最后阶段自动合并用户的「YAML 全局覆写」：

```text
Mio 基础配置（订阅 / 策略组 / 手动规则 / 内置规则 / 链式节点 / DNS / TUN）
  └─► YAML 全局覆写（深度合并 + prepend/append 列表操作符 + 悬空 provider 自动兼容）
        └─► 受保护字段回写（external-controller / secret / 内部探针）
              └─► mihomo -t 真内核校验 ─► 热重载生效
```

### 3. 合并规则与专用操作符
覆写 YAML 根节点必须是一个 **Mapping（键值对）**。

1. **Map 递归深度合并（Deep Merge）**
   - 嵌套对象（如 `dns`、`tun`、`sniffer`、`hosts`、`experimental`、`profile`）会与 Mio 默认配置**逐键深度合并**，未写出的字段保持不变。
   - 若要删除某个键，将其显式设为 `null`（例如 `hosts: {{ example.com: null }}`）。
   - 标量值与普通数组字段（如 `dns.nameserver`）会直接替换为覆写值。

2. **7 个专用列表操作符（合并后自动移除，不会污染最终 Mihomo 配置）**

| 操作符 | 作用位置 | 说明 |
| :--- | :--- | :--- |
| `prepend-rules` | `rules` 最顶部 | 优先级高于内置规则与订阅规则，自动去重 |
| `append-rules` | `rules` 末尾 **`MATCH,...` 兜底规则之前** | 智能避开兜底规则，确保追加规则真实可命中 |
| `prepend-proxies` | `proxies` 顶部 | 追加自定义出站节点 |
| `append-proxies` | `proxies` 末尾 | 追加自定义出站节点 |
| `prepend-proxy-groups` | `proxy-groups` 顶部 | 新增前置策略组（普通建组优先用 `save_proxy_group`） |
| `append-proxy-groups` | `proxy-groups` 末尾 | 新增后置策略组（普通建组优先用 `save_proxy_group`） |
| `append-fake-ip-filter` | `dns.fake-ip-filter` 末尾 | 向 Fake-IP 绕过列表追加域名模式并自动去重 |

3. **受保护字段（自动忽略并告警，防止控制面失联）**
   - `external-controller`、`secret`：由 Mio 设置页统一托管，不可通过覆写修改。
   - `__mio_probe_in`（监听）、`__MioProbe`（隐藏组）与 `__MioRelay_*`：Mio 内部探测与链式中转专用，不可覆写。

### 4. AI 推荐安全修改流程（必读）
在通过 MCP 修改全局覆写时，**必须遵循「先读取 → 合并修改 → 先预检 → 再保存」**：
1. 调用 MCP 工具 `get_global_override` 读取当前 `{{"enabled": bool, "yaml": "..."}}`，避免把用户原有覆写覆盖丢失；
2. 调用 MCP 工具 `validate_global_override` 提交 `{{"enabled": true, "yaml": "..."}}`，Mio 会生成完整配置并执行真实 **`mihomo -t`** 校验；
3. 检查返回 `valid === true` 及 `warnings` 数组，确认无误后再调用 `save_global_override` 保存并热重载。

### 5. 常用完整示例（可直接套用）

#### 示例 A：自定义国内 DoH + Fake-IP 绕过
```yaml
dns:
  default-nameserver:
    - 223.5.5.5
    - 119.29.29.29
  nameserver:
    - https://dns.alidns.com/dns-query
    - https://doh.pub/dns-query
  proxy-server-nameserver:
    - https://dns.alidns.com/dns-query
append-fake-ip-filter:
  - "+.corp.internal"
  - "+.stun.*.*"
```

#### 示例 B：逻辑复合规则（如禁用 QUIC / UDP 443）
```yaml
prepend-rules:
  - DOMAIN-SUFFIX,corp.internal,DIRECT
  - DOMAIN-SUFFIX,openai.com,{example_group}
append-rules:
  - AND,((NETWORK,UDP),(DST-PORT,443)),REJECT
```

#### 示例 C：自定义静态 Hosts 与 TUN / Sniffer 微调
```yaml
hosts:
  nas.home: 192.168.1.10
  router.home: 192.168.1.1
tun:
  mtu: 1500
sniffer:
  enable: true
  force-dns-mapping: true
```

### 6. 常见避坑清单
- **严禁在覆写中硬编码 `use: [sub-xxxxxxxx]`**：单订阅模式下不生成 `proxy-providers`，且订阅停用/删除后该 ID 会失效；如需基于特定节点建组，请直接调用 MCP 工具 **`save_proxy_group`** 并传入 `selectedNodes`（自动兼容前缀变化、订阅启停与模式切换）。
- 规则引用的目标策略组名**必须存在**（从上方「当前实例可用策略组」中选用，或用 `DIRECT` / `REJECT`），否则 `mihomo -t` 会报错。
- 避免整段重写 `rules:`（会清空 Mio 的设备分流、手动规则与内置规则），优先使用 `prepend-rules` / `append-rules`。
- 若覆写后网络异常，可在设置页关闭「YAML 全局覆写」总开关或通过 `save_global_override(enabled: false)` 一键临时绕过。
"#
    )
}

/// Renders the complete live MCP operation manual returned by `mio://guide/full` / `get_ai_guide`.
pub fn render_full_ai_guide(cfg: &AppConfig, ctx: &AiGuideRuntimeContext) -> String {
    let s = &cfg.settings;
    let route_mode = if s.use_client_rules {
        "多合一合并模式（客户端内置场景规则 + 多订阅合并）"
    } else {
        "单订阅独占模式（沿用单个订阅原生规则与策略组）"
    };
    let core_ver = ctx.core_version.as_deref().unwrap_or("未检测到");
    let core_state = if ctx.core_running { "运行中" } else { "已停止" };
    let groups_bullets = if ctx.active_groups.is_empty() {
        "- （暂无可用策略组，仅可使用 `DIRECT` / `REJECT`）".to_string()
    } else {
        ctx.active_groups
            .iter()
            .map(|g| format!("- `{}`", g))
            .collect::<Vec<_>>()
            .join("\n")
    };

    let mcp_url = if ctx.api_base_url.ends_with("/mcp") {
        ctx.api_base_url.clone()
    } else if let Some(prefix) = ctx.api_base_url.strip_suffix("/api") {
        format!("{}/mcp", prefix)
    } else {
        format!("{}/mcp", ctx.api_base_url.trim_end_matches('/'))
    };

    let auth_banner = if ctx.is_openwrt {
        "> 本手册由运行中的 Mio (OpenWrt) 实例实时生成。AI 工具请统一通过 **Streamable HTTP MCP (`POST /mcp`)** 接入；若路由器启用了管理密码，请携带登录后换取的 `Authorization: Bearer <TOKEN>` 请求头。"
    } else {
        "> 本手册由运行中的 Mio 桌面实例实时生成。桌面端对外**仅暴露纯 MCP 端点 (`POST /mcp`)**（已移除旧 `/api/*` REST 接口），请求需携带 `Authorization: Bearer <localApiToken>`，并内置 CSRF / Origin / 本机回环 Host 防 DNS Rebinding 保护。"
    };

    let platform_tools = if ctx.is_openwrt {
        r#"| 局域网设备分流（OpenWrt） | `get_lan_devices`、`save_device_policy`、`delete_device_policy` |
| 路由器诊断日志（OpenWrt） | `get_router_logs`（系统日志、内存、fw4 透明代理状态与冲突检测） |"#
    } else {
        r#"| 系统代理与进程（桌面端） | `toggle_system_proxy`、`get_system_processes`、`run_leak_test`（DNS / IPv6 / WebRTC 隐私泄露检测） |
| 内置规则集检索（桌面端） | `query_ruleset_entries`（分页查 `.mrs`）、`search_all_rulesets`（跨 25 份规则集反查域名） |"#
    };

    let ctrl_note = if ctx.is_openwrt {
        format!(
            "`127.0.0.1:{}`（仅路由器本机回环可连；远程 AI 请统一通过 MCP 工具操作）",
            s.controller_port
        )
    } else {
        format!(
            "`http://127.0.0.1:{}`（内核原生只读观测接口；任何持久化改动请一律走 Mio MCP）",
            s.controller_port
        )
    };

    let yaml_guide = render_yaml_override_guide(cfg, &ctx.active_groups);

    format!(
        r#"# Mio MCP 实时操作手册

{auth_banner}

## 1. 当前运行态速览

| 项目 | 当前值 |
| :--- | :--- |
| 运行环境 | `{platform}` |
| Mio 版本 / Mihomo 内核 | `v{app_ver}` / `{core_ver}`（状态：**{core_state}**） |
| 原生 MCP 端点（Streamable HTTP） | `POST {mcp_url}` |
| 代理混合端口 (`mixedPort`) | `127.0.0.1:{mixed_port}`（Allow LAN: `{allow_lan}`） |
| Mihomo 原生控制端口 | {ctrl_note} |
| 代理模式 / 规则模式 | `{proxy_mode}` / {route_mode} |
| TUN / 系统代理 | TUN `{tun}` / 系统代理 `{sys_proxy}` |
| YAML 全局覆写 | `{ov_enabled}` |

### 当前实例活跃策略组
{groups_bullets}

---

## 2. MCP Resources（动态知识与状态）

| Resource URI | MIME | 用途 |
| :--- | :--- | :--- |
| `mio://guide/yaml` | `text/markdown` | YAML 全局覆写完整教程（修改覆写前必读） |
| `mio://guide/full` | `text/markdown` | 本完整实时 MCP 操作手册 |
| `mio://state` | `application/json` | 当前脱敏完整运行状态（隐藏密钥、密码与订阅令牌） |

---

## 3. 全量 MCP Tools 目录（覆盖全部手动操作）

> **核心原则**：凡是能通过原生工具完成的操作（建策略组、加规则、加自建/链式节点、调设置），**一律使用原生 MCP 工具**，不要绕路塞进 `save_global_override`。

| 分类 | 工具列表 |
| :--- | :--- |
| **内核与运行模式** | `get_state`、`start_core`、`stop_core`、`restart_core`、`clear_cache`、`set_mode`、`toggle_tun`、`get_generated_yaml` |
| **策略分组与测速探测** | `get_proxies`、`select_proxy`、`test_proxy_delay`、`test_group_delay`、`save_proxy_group`（支持 `selectedNodes` 指定节点）、`delete_proxy_group`、`reorder_proxy_groups`、`reorder_single_sub_groups`、`probe_node_exit` |
| **订阅与自建/链式节点** | `import_url_subscription`、`save_subscription`、`save_uploaded_subscription`、`get_subscription_yaml`、`save_subscription_yaml`、`set_subscription_update_proxy`（指定直连/代理组逐节点轮询/单节点更新）、`inspect_subscription_config`、`toggle_subscription`、`activate_single_subscription`、`delete_subscription`、`refresh_subscription`、`refresh_providers`、`parse_node_uris`、`save_custom_node`、`toggle_custom_node`、`delete_custom_node` |
| **分流规则与路由诊断** | `save_rule`、`toggle_rule`、`delete_rule`、`apply_builtin_ruleset`、`get_rule_providers`、`update_rule_provider`、`test_route` |
| **流量、连接与日志** | `get_traffic`、`get_traffic_stats`、`clear_traffic_stats`、`get_connections`、`close_connection`、`close_all_connections`、`get_logs`、`clear_logs` |
{platform_tools}
| **设置、更新、同步与覆写** | `update_settings`、`check_app_update`、`check_core_update`、`export_backup`、`inspect_backup`、`import_backup`、`test_webdav`、`push_webdav`、`pull_webdav_inspect`、`get_yaml_override_guide`、`get_global_override`、`validate_global_override`、`save_global_override` |

---

## 4. 典型 AI 协作范式

1. **新建指定节点专线分组并配分流规则（正确示范）**：
   - 先调用 `get_proxies` 获取准确节点名；
   - 调用 `save_proxy_group`（如 `groupType: "fallback"`, `selectedNodes: ["节点A", "节点B"]`）；
   - 调用 `save_rule`（`ruleType: "DOMAIN"`, `payload: "api.example.com"`, `action: "你的专线分组名"`）；
   - 调用 `test_route` 验证命中链路与最终落地节点。
2. **排查某域名为什么走错线路**：
   - 调用 `test_route(target: "claude.ai")` 查看四层优先级命中的精确阶段与规则；
   - 如需验证单节点出口归属地或 AI/流媒体解锁，调用 `probe_node_exit(nodeName: "...")`（全程不打断用户当前连接）。
3. **底层 Mihomo 定制（如 DNS / Hosts / Sniffer）**：
   - 先读取 `mio://guide/yaml` → `get_global_override` → `validate_global_override`（真实 `mihomo -t` 预检）→ `save_global_override`。

---

{yaml_guide}
"#,
        auth_banner = auth_banner,
        platform = ctx.platform,
        app_ver = ctx.app_version,
        core_ver = core_ver,
        core_state = core_state,
        mcp_url = mcp_url,
        mixed_port = s.mixed_port,
        allow_lan = s.allow_lan,
        ctrl_note = ctrl_note,
        proxy_mode = s.mode,
        route_mode = route_mode,
        tun = s.enable_tun,
        sys_proxy = s.system_proxy,
        ov_enabled = if cfg.global_override.enabled {
            "已开启"
        } else {
            "未开启"
        },
        groups_bullets = groups_bullets,
        platform_tools = platform_tools,
        yaml_guide = yaml_guide,
    )
}
