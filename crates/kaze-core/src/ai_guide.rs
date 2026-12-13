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

### 1. 工作原理与生效顺序
Mio 每次生成 `runtime/config.yaml` 时（无论处于 **多合一合并模式** 还是 **单订阅模式**），都会在最后阶段自动合并用户的「YAML 全局覆写」：

```text
Mio 基础配置（订阅 / 策略组 / 手动规则 / 内置规则 / 链式节点 / DNS / TUN）
  └─► YAML 全局覆写（深度合并 + prepend/append 列表操作符）
        └─► 受保护字段回写（external-controller / secret / 内部探针）
              └─► mihomo -t 真内核校验 ─► 热重载生效
```

- **绝对不要直接手改 `runtime/config.yaml`**：该文件每次重载都会被 Mio 重新生成；所有持久定制都应通过「YAML 全局覆写」或 Mio API 写入 `config.json`。

### 2. 合并规则与专用操作符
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
| `prepend-proxy-groups` | `proxy-groups` 顶部 | 新增前置策略组 |
| `append-proxy-groups` | `proxy-groups` 末尾 | 新增后置策略组 |
| `append-fake-ip-filter` | `dns.fake-ip-filter` 末尾 | 向 Fake-IP 绕过列表追加域名模式并自动去重 |

3. **受保护字段（自动忽略并告警，防止控制面失联）**
   - `external-controller`、`secret`：由 Mio 设置页统一托管，不可通过覆写修改。
   - `__mio_probe_in`（监听）与 `__MioProbe`（隐藏组）：Mio 单节点出口与 AI 解锁探测专用，不可覆写。

### 3. AI 推荐安全修改流程（必读）
在通过 API 写入全局覆写时，**必须遵循「先读取 → 合并修改 → 先预检 → 再保存」**：
1. `GET /api/override` 读取当前 `{{"enabled": bool, "yaml": "..."}}`，避免把用户原有覆写覆盖丢失；
2. `POST /api/override/validate` 提交 `{{"enabled": true, "yaml": "..."}}`，Mio 会生成完整配置并执行真实 **`mihomo -t`** 校验；
3. 检查返回 `valid === true` 及 `warnings` 数组，确认无误后再调用 `PUT /api/override` 保存并热重载。

### 4. 常用完整示例（可直接套用）

#### 示例 A：自定义国内 DoH + 境外 DoH DNS 与 Fake-IP 绕过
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

#### 示例 B：前置自定义分流 + 后置禁用 QUIC（UDP 443）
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
  strict-route: true
sniffer:
  enable: true
  force-dns-mapping: true
```

#### 示例 D：追加自定义节点与独立策略组
```yaml
append-proxies:
  - name: "自建住宅 SOCKS5"
    type: socks5
    server: 1.2.3.4
    port: 1080
    username: demo
    password: secret
append-proxy-groups:
  - name: "住宅专用"
    type: select
    proxies:
      - "自建住宅 SOCKS5"
      - DIRECT
prepend-rules:
  - DOMAIN-SUFFIX,chatgpt.com,住宅专用
```

### 5. 常见避坑清单
- 规则引用的目标策略组名**必须存在**（请直接从上方「当前实例可用策略组」中选用，或用 `DIRECT` / `REJECT`），否则 `mihomo -t` 会报错。
- 避免整段重写 `rules:`（会清空 Mio 的设备分流、手动规则与内置规则），优先使用 `prepend-rules` / `append-rules`。
- 若覆写后网络异常，可在设置页直接关闭「YAML 全局覆写」总开关一键临时绕过（不会丢失已编写的 YAML）。
"#
    )
}

/// Renders the complete live AI operation manual returned by `GET /api/ai-guide`.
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

    let auth_banner = if ctx.is_openwrt {
        "> 本页面由当前运行中的 Mio (OpenWrt) 实例动态生成。若路由器设置了管理密码，请先调用 `POST /api/auth/login`（`{\"password\":\"...\"}`）换取 `token`，后续请求携带 `Authorization: Bearer <TOKEN>`；若未设密码，发送无请求体的变更请求（如 `POST /api/core/restart`、`DELETE /api/connections`）时请附带 `-H \"X-Mio-Client: 1\"`。"
    } else {
        "> 本页面由当前运行中的 Mio 实例动态生成。**所有 Mio API 请求均需携带请求头 `Authorization: Bearer <TOKEN>`**（除 `/api/health` 外）。"
    };

    let ctrl_row_desc = if ctx.is_openwrt {
        format!(
            "`http://127.0.0.1:{}`（**仅路由器本机回环可访问，局域网设备无法直连**，需在路由器 SSH 内部访问）",
            s.controller_port
        )
    } else {
        format!(
            "`http://127.0.0.1:{}`（需 `Authorization: Bearer <controllerSecret>`）",
            s.controller_port
        )
    };

    let core_section = if ctx.is_openwrt {
        format!(
            r#"## 5. Mihomo External Controller (`127.0.0.1:{ctrl_port}`，仅路由器本机 SSH)

> **重要提醒**：OpenWrt 下 Mihomo 外部控制接口仅监听在路由器自身的 `127.0.0.1:{ctrl_port}`，**局域网电脑上的 AI 不能访问 `http://127.0.0.1:{ctrl_port}`**（否则会误连电脑本机）。请统一通过上方 OpenWrt Mio 控制 API (`{api_base}`) 观测与管理；仅当你在路由器 SSH 终端内排查时，才可直接调用：

```bash
# 仅限在 OpenWrt 路由器 SSH 终端内执行
curl -sS "http://127.0.0.1:{ctrl_port}/dns/query?name=chatgpt.com&type=A" \
  -H "Authorization: Bearer $CORE_SECRET"
```"#,
            ctrl_port = s.controller_port,
            api_base = ctx.api_base_url,
        mcp_url = mcp_url,
        )
    } else {
        format!(
            r#"## 5. Mihomo External Controller (`:{ctrl_port}`) 常用只读观测接口

> 认证头：`Authorization: Bearer <controllerSecret>`（可在 `设置 → 高级与调试 → Mihomo 外部控制接口` 查看，或从 `GET /api/state` 的 `config.settings.controllerSecret` 读取）。

```bash
# 查询内核实时解析某域名的 DNS 结果
curl -sS "http://127.0.0.1:{ctrl_port}/dns/query?name=chatgpt.com&type=A" \
  -H "Authorization: Bearer $CORE_SECRET"

# 读取内核当前实际加载的全部路由规则
curl -sS "http://127.0.0.1:{ctrl_port}/rules" \
  -H "Authorization: Bearer $CORE_SECRET"

# 读取所有代理与策略组实时元数据
curl -sS "http://127.0.0.1:{ctrl_port}/proxies" \
  -H "Authorization: Bearer $CORE_SECRET"
```"#,
            ctrl_port = s.controller_port,
        )
    };

    let platform_specific_routes = if ctx.is_openwrt {
        r#"| `POST` | `/api/auth/login` | 登录换取 Bearer Token：`{"password":"路由器密码"}`（无需密码时可跳过） |
| `GET` | `/api/runtime` | 公开接口：探测 OpenWrt 运行状态与鉴权要求 |
| `POST` | `/api/tun` | 开关 OpenWrt 透明代理（TUN + fw4）：`{"enabled": true}` |
| `GET` | `/api/lan-devices` | 获取局域网自动发现设备（DHCP/ARP/活跃连接汇总） |
| `POST` | `/api/device-policies` | 新增/更新局域网设备级最高优先级分流策略 |
| `DELETE` | `/api/device-policies/{id}` | 删除设备分流策略 |
| `GET` | `/api/router-logs` | 读取 OpenWrt 路由器系统与透明代理诊断日志 |"#
    } else {
        r#"| `GET` | `/api/health` | 公开探活接口（无需鉴权），返回 Mio 版本与健康状态 |
| `POST` | `/api/system-proxy` | 开关桌面系统代理：`{"enabled": true}` |
| `POST` | `/api/tun` | 开关桌面虚拟网卡 TUN：`{"enabled": true}`（仅在已完成权限授权时可用） |
| `GET` | `/api/rule-providers/{name}/entries?q=&offset=0&limit=50` | 分页检索内置 `.mrs` 规则集条目 |
| `GET` | `/api/rule-providers/search?q=example.com` | 跨全部内置规则集反查域名归属 |"#
    };

    let yaml_guide = render_yaml_override_guide(cfg, &ctx.active_groups);
    let mcp_url = if let Some(prefix) = ctx.api_base_url.strip_suffix("/api") {
        format!("{}/mcp", prefix)
    } else {
        format!("{}/mcp", ctx.api_base_url.trim_end_matches('/'))
    };

    format!(
        r#"# Mio AI 操作指南（实时实例上下文）

{auth_banner}

## 1. 当前运行态速览

| 项目 | 当前值 |
| :--- | :--- |
| 运行环境 | `{platform}` |
| Mio 版本 / Mihomo 内核 | `v{app_ver}` / `{core_ver}`（状态：**{core_state}**） |
| Mio 控制 API / 原生 MCP 端点 | `{api_base}` · MCP: `{mcp_url}` |
| 代理混合端口 (`mixedPort`) | `127.0.0.1:{mixed_port}`（Allow LAN: `{allow_lan}`） |
| Mihomo 原生外部控制端口 | {ctrl_row_desc} |
| 代理模式 / 规则模式 | `{proxy_mode}` / {route_mode} |
| TUN / 系统代理 | TUN `{tun}` / 系统代理 `{sys_proxy}` |
| YAML 全局覆写 | `{ov_enabled}` |

### 当前实例活跃策略组
{groups_bullets}

---

## 2. 原生 MCP Server（推荐给 Cursor / Claude / Antigravity）

Mio 原生内置 **MCP Streamable HTTP (`POST {mcp_url}`)**，复用相同的 Bearer Token 与防 DNS Rebinding 保护，AI 客户端无需拼接 `curl` 即可直接调用工具与读取实时教程：

- **MCP Resources（静态/动态知识文档）**：
  - `mio://guide/yaml` — **YAML 全局覆写完整教程**（含当前实例策略组、7 个列表操作符与完整示例）
  - `mio://guide/full` — 当前实例完整实时 AI 操作手册
  - `mio://state` — 当前脱敏运行状态 JSON
- **MCP Tools（诊断 + 受控写入）**：
  - 只读诊断：`get_state`、`get_proxies`、`get_connections`、`get_traffic_stats`、`get_logs`、`test_route`、`probe_node_exit`、`get_global_override`、`get_yaml_override_guide`
  - 受控写入：`set_mode`、`select_proxy`、`save_rule`、`delete_rule`、`validate_global_override`、`save_global_override`

---

## 3. 双端口分工决策（REST API & Mihomo 原生端口）

| 你的目标 | 应该调用哪个端口 | 原因 |
| :--- | :--- | :--- |
| **持久化修改配置**（增删规则、切模式、加订阅/链式节点、修改 YAML 全局覆写、开关系统代理/TUN） | **Mio 控制 API** (`{api_base}`) | Mio 会校验配置、写入 `config.json` 并重新生成 `runtime/config.yaml` 热重载 |
| **高级诊断**（路由模拟查域名走哪条规则、静默测试单节点出口 IP 与 ChatGPT/Claude/Gemini/Netflix 解锁） | **Mio 控制 API** (`{api_base}`) | Mio 独有编排能力，不会打断当前全局代理线路 |
| **只读实时观测 / 流式监控**（实时流量流 `/traffic`、内核原始日志流 `/logs`、原生 DNS 解析测试 `/dns/query`、内存态 `/rules` 与 `/connections`） | **Mihomo External Controller** (`127.0.0.1:{ctrl_port}`，仅内核所在主机本地可连) | 内核原生接口，低延迟、支持 WebSocket 流式订阅 |

> **关键警示**：直接向 Mihomo (`:{ctrl_port}`) 发送 `PATCH /configs` 等写操作只改内存态，Mio 下次重载会覆盖掉。任何需要持久生效的配置变更，一律调用 **Mio 控制 API**。

---

## 4. Mio 控制 API 核心接口速查

### 状态、诊断与观测
| 方法 | 路径 | 用途 / 请求体 |
| :--- | :--- | :--- |
| `GET` | `/api/ai-guide` | 获取本完整 Markdown 文档（加 `?section=yaml` 仅输出 YAML 覆写教程） |
| `GET` | `/api/state` | 获取完整 `AppStateSnapshot`（已自动脱敏外部密码与 API Token） |
| `GET` | `/api/proxies` | 获取所有策略组、当前选中节点、实时延迟与订阅节点池 |
| `GET` | `/api/connections` | 获取活跃连接列表与累计流量 |
| `GET` | `/api/traffic-stats?days=7` | 获取近 7/30 天历史流量趋势与 Top 应用/设备/节点统计（`DELETE` 可清空） |
| `DELETE` | `/api/connections` | 断开全部活跃连接（`DELETE /api/connections/{{id}}` 断开单条） |
| `GET` | `/api/logs` | 获取客户端与内核近期运行日志 |
| `GET` | `/api/generated-yaml` | 返回 JSON `{{"yaml": "..."}}`，查看当前实际生效的完整 `runtime/config.yaml` |
| `POST` | `/api/diagnostics/route-test` | 路由分流模拟：`{{"target":"chatgpt.com","processName":"","sourceIp":""}}` |
| `POST` | `/api/diagnostics/probe-node` | 单节点静默出口与 AI/流媒体解锁检测：`{{"nodeName":"节点名"}}` |

### 节点、模式与规则控制
| 方法 | 路径 | 用途 / 请求体 |
| :--- | :--- | :--- |
| `POST` | `/api/mode` | 切换代理模式：`{{"mode":"rule"}}`（可选值 `rule` / `global` / `direct`） |
| `POST` | `/api/proxies/select` | 切换策略组节点：`{{"group":"Proxy 节点选择","proxy":"节点名"}}` |
| `POST` | `/api/proxies/test-group` | 测速整个策略组：`{{"group":"AI 服务"}}` |
| `POST` | `/api/proxies/test-node` | 测速单个节点：`{{"proxy":"节点名"}}` |
| `POST` | `/api/rules/save` | 新增/编辑手动规则：`{{"id":"","ruleType":"DOMAIN-SUFFIX","payload":"example.com","action":"DIRECT","enabled":true,"comment":"备注","noResolve":false}}` |
| `POST` | `/api/rules/{{id}}/toggle` | 启停规则：`{{"enabled":true}}` |
| `DELETE` | `/api/rules/{{id}}` | 删除手动规则 |
| `POST` | `/api/custom-nodes/parse` | 解析节点 URI / 住宅代理文本：`{{"input":"vless://..."}}` |
| `POST` | `/api/custom-nodes` | 保存自建/链式落地节点（直接传 `CustomNode` 或 `{{"node":..., "selectAfterSave":true}}`） |
| `POST` | `/api/subscriptions/import-url` | 导入远程订阅：`{{"url":"https://...","name":"可选名称"}}` |
| `POST` | `/api/providers/refresh` | 刷新全部订阅节点 |
| `POST` | `/api/core/restart` | 重启 Mihomo 内核（另有 `/api/core/start`、`/api/core/stop`） |

### YAML 全局覆写
| 方法 | 路径 | 用途 / 请求体 |
| :--- | :--- | :--- |
| `GET` | `/api/override` | 读取当前全局覆写：`{{"enabled":bool,"yaml":"..."}}` |
| `POST` | `/api/override/validate` | **保存前预检**（真实 `mihomo -t`）：`{{"enabled":true,"yaml":"..."}}` |
| `PUT` | `/api/override` | 校验通过后保存并热重载：`{{"enabled":true,"yaml":"..."}}` |

### 平台专属接口
| 方法 | 路径 | 用途 |
| :--- | :--- | :--- |
{platform_specific_routes}

### 常用 `curl` 配方
```bash
# 1) 排查某域名当前会命中哪条规则和最终出口节点
curl -sS -X POST "{api_base}/diagnostics/route-test" \
  -H "Authorization: Bearer $MIO_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{{"target":"claude.ai"}}'

# 2) 新增一条置顶分流规则（立即重载生效）
curl -sS -X POST "{api_base}/rules/save" \
  -H "Authorization: Bearer $MIO_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{{"id":"","ruleType":"DOMAIN-SUFFIX","payload":"example.com","action":"DIRECT","enabled":true,"comment":"AI 添加","noResolve":false}}'

# 3) 预检并应用 YAML 全局覆写
curl -sS -X POST "{api_base}/override/validate" \
  -H "Authorization: Bearer $MIO_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{{"enabled":true,"yaml":"hosts:\n  nas.home: 192.168.1.10\n"}}'
```

---

{core_section}

---

{yaml_guide}
"#,
        auth_banner = auth_banner,
        platform = ctx.platform,
        app_ver = ctx.app_version,
        core_ver = core_ver,
        core_state = core_state,
        api_base = ctx.api_base_url,
        mixed_port = s.mixed_port,
        allow_lan = s.allow_lan,
        ctrl_port = s.controller_port,
        ctrl_row_desc = ctrl_row_desc,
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
        platform_specific_routes = platform_specific_routes,
        core_section = core_section,
        yaml_guide = yaml_guide,
    )
}
