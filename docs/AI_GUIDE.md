# Mio MCP 操作指南（面向 AI Agent / Claude Code / Cursor / Codex / Antigravity）

> 本文档专供 AI 工具接入与运维 Mio（桌面端 Windows / macOS / Linux 与 OpenWrt 路由器端）。
> 连接到运行中的 Mio MCP Server 后，**请优先读取 MCP Resource `mio://guide/full` 或 `mio://guide/yaml`**，即可获取当前实例的实时端口、活跃策略组名称与完整规范。

---

## 1. 纯 MCP 接入架构与选型原则

桌面端对外**仅暴露原生 MCP Server（`POST /mcp`）**，已彻底移除旧版桌面 REST `/api/*` 接口；OpenWrt 端同样统一通过 `POST /mcp` 为 AI 提供完整控制能力（其内置 `/api/*` 仅服务路由器 Web 管理面板）：

| 服务 | 默认端点 | 鉴权方式 | 说明 |
| :--- | :--- | :--- | :--- |
| **Mio 桌面端 MCP Server** | `POST http://127.0.0.1:19198/mcp`（默认关闭，在「设置 → 高级与调试 → 本地 MCP 服务」开启） | `Authorization: Bearer <localApiToken>` | 纯 MCP 端点，覆盖全部手动 UI 操作；强校验 `Sec-Fetch-Site`、`Origin` 与回环 `Host` 防 DNS Rebinding |
| **Mio OpenWrt MCP Server** | `POST http://<router-ip>:9098/mcp` | 若启用管理密码需带 `Authorization: Bearer <token>`；未设密码可免密局域网调用 | 完整支持透明代理、局域网设备分流与路由器诊断日志，拦截浏览器 `Origin` 与公网 `Host` |
| **Mihomo 外部控制接口** | `http://127.0.0.1:19097`（仅内核所在主机回环） | `Authorization: Bearer <controllerSecret>` | 仅作内核底层只读观测（如 `/dns/query`）；直接写 Mihomo 仅改内存态，重载会丢失 |

### MCP 配置示例（直接粘贴到 AI 客户端）

```json
{
  "mcpServers": {
    "mio": {
      "type": "http",
      "url": "http://127.0.0.1:19198/mcp",
      "headers": {
        "Authorization": "Bearer mio-你的令牌"
      }
    }
  }
}
```

### AI 操作铁律
1. **凡是有原生 MCP 工具的能力，一律优先用原生工具**：
   - 建/改策略分组（包括指定具体节点或建 `fallback`/`url-test` 专线）→ 用 **`save_proxy_group`**（传 `selectedNodes` 或 `filter`）；
   - 增/改/开关/删除分流规则 → 用 **`save_rule` / `toggle_rule` / `delete_rule`**；
   - 加独立节点或链式代理（`dialer-proxy`）→ 用 **`save_custom_node`**；
   - 改端口、DNS Fake-IP、TUN 协议栈、多合一/单订阅切换等设置 → 用 **`update_settings`**。
2. **严禁在 `save_global_override` 中硬编码 `use: [sub-xxxxxxxx]`**：单订阅模式不生成 `proxy-providers`，且停用或删除订阅后该 ID 会失效；原生 `save_proxy_group` 会自动兼容多订阅前缀变化、订阅增删与模式切换。
3. **禁止直接手改 `runtime/config.yaml`**：该文件每次启动/重载由 Mio 根据 `config.json` 重新生成；仅在需要原生工具未暴露的 Mihomo 底层字段（如自定义 `dns`、`hosts`、`sniffer`、`tun.mtu`、`AND/OR` 复合规则）时使用 YAML 全局覆写。
4. **写覆写前先读再测再存**：严格按 `get_global_override` → 合并修改 → `validate_global_override`（真实 `mihomo -t` 预检）→ `save_global_override` 执行。

---

## 2. MCP Resources（动态知识与状态）

| URI | MIME | 说明 |
| :--- | :--- | :--- |
| `mio://guide/full` | `text/markdown` | 实时完整操作手册（含当前端口、模式、全部活跃策略组与工具目录） |
| `mio://guide/yaml` | `text/markdown` | 实时 YAML 全局覆写编写规范与示例 |
| `mio://state` | `application/json` | 当前完整脱敏运行状态（自动隐藏控制密钥、WebDAV 密码、订阅令牌与节点私密 URI） |

---

## 3. 全量 MCP Tools 清单（覆盖全部手动操作）

> MCP 会按当前运行平台自动过滤工具列表：桌面端只暴露桌面可用工具，OpenWrt 端只暴露路由器可用工具。

### 3.1 内核与运行态
- `get_state`：获取脱敏全局状态（配置、内核运行情况、TUN 权限、版本）
- `start_core` / `stop_core` / `restart_core` / `clear_cache`：启停、重启 Mihomo 内核或清除 Fake-IP 缓存重建会话
- `set_mode`：切换分流模式（`rule` / `global` / `direct`）
- `toggle_system_proxy`（桌面端）：开关操作系统代理
- `toggle_tun`：开关桌面端虚拟网卡 TUN（需已完成授权）或 OpenWrt 透明代理（TUN + `fw4`）
- `get_generated_yaml`：查看当前生效的完整 `runtime/config.yaml`（自动脱敏 `secret`）

### 3.2 代理节点、策略分组与解锁探测
- `get_proxies`：获取全部策略组、当前选中项、完整物理节点池与延迟
- `select_proxy`：切换指定策略组的当前出站节点
- `test_proxy_delay` / `test_group_delay`：测试单个节点或整个策略组延迟
- `save_proxy_group`：新建或编辑原生策略分组（`select` / `url-test` / `fallback` / `load-balance`，支持 `selectedNodes` 指定具体物理节点、`filter` 正则、`subscriptionIds`、`testUrl`、`interval`、`comment`）
- `delete_proxy_group`：按 ID 删除自定义策略分组（关联规则自动回退主分组）
- `reorder_proxy_groups` / `reorder_single_sub_groups`：调整多合一或单订阅策略组展示顺序
- `probe_node_exit`：通过隔离探针通道静默检测单节点真实出口 IP、归属地、ASN、住宅倾向及 OpenAI/Claude/Gemini/YouTube/Netflix/Disney+ 解锁状态（不打断当前上网线路）

### 3.3 订阅管理与自建/链式代理节点
- `import_url_subscription`：通过远程 URL 导入订阅（支持 `updateProxy` 指定直连、代理组逐节点轮询或单个节点）
- `save_subscription` / `save_uploaded_subscription`：新增/编辑订阅属性（含 `updateProxy`）或直接传入 YAML 文本创建本地订阅
- `get_subscription_yaml` / `save_subscription_yaml` / `set_subscription_update_proxy` / `inspect_subscription_config`：查看（URL 脱敏 + 长度上限保护）、编辑 YAML/更新通道、单独设置更新代理组/节点或解析单订阅原生策略组与规则摘要
- `toggle_subscription` / `activate_single_subscription` / `delete_subscription`：启停订阅、切换单订阅激活项或删除订阅（重载失败自动原子回滚）
- `refresh_subscription` / `refresh_providers`：手动刷新单个（支持临时或已保存的 `updateProxy`：代理组自动挨个轮询组内节点直到成功即停）或全部已启用远程订阅
- `parse_node_uris`：批量解析 `vless://` / `vmess://` / `trojan://` / `ss://` / `hy2://` / `socks5://` / `http://` / `ip:port:user:pass` 分享链接
- `save_custom_node` / `toggle_custom_node` / `delete_custom_node`：管理自建与链式代理节点（支持 `source: "uri"` 或 `"existing"` 克隆已有订阅节点 + `dialerProxy` 前置中转 + `targetGroups` 目标分组）

### 3.4 分流规则、内置规则集与路由诊断
- `save_rule` / `toggle_rule` / `delete_rule`：管理高优先级手动规则与开关内置场景规则
- `apply_builtin_ruleset`：恢复客户端内置推荐策略分组与规则集（保留手动规则）
- `get_rule_providers` / `update_rule_provider`：查看或在线同步 25 份内置 `.mrs` 规则集
- `query_ruleset_entries` / `search_all_rulesets`（桌面端）：分页搜索指定 `.mrs` 规则集或跨 25 份规则集反查域名归属
- `test_route`：按 Mio 真实四层优先级离线模拟路由命中结果（支持域名/IP + 桌面进程名/OpenWrt 来源设备 IP）

### 3.5 流量、实时连接、进程、设备分流与日志
- `get_traffic` / `get_traffic_stats` / `clear_traffic_stats`：实时速率与近 1–30 天历史流量统计及 Top 应用/设备/节点排行
- `get_connections` / `close_connection` / `close_all_connections`：查看活跃/历史连接或精准/全量断开连接
- `get_system_processes`（桌面端）：获取任务管理器级运行中顶层应用进程列表与内存占用
- `get_lan_devices` / `save_device_policy` / `delete_device_policy`（OpenWrt）：局域网设备自动发现与最高优先级设备分流控制
- `get_logs` / `clear_logs` / `get_router_logs`（OpenWrt）：内核运行日志与路由器系统/防火墙诊断日志

### 3.6 设置、全局覆写、更新检查与跨端同步
- `update_settings`：按字段增量修改常规与网络设置（`mode`、`useClientRules`、`activeSingleSubId`、`mixedPort`、`allowLan`、`ipv6`、`dnsFakeIp`、`tunStack`、`tunStrictRoute`、`autoCloseConnections`、`enableSniffer`、`tcpConcurrent`、`unifiedDelay`、`logLevel`、`testUrl`、`bypassDomains`、`fakeIpFilterExtra`、`theme`、`autoStartCore`、`autoCheckUpdate`、`updateCheckIntervalMins`；保护控制密钥与监听配置不可被锁定）
- `get_yaml_override_guide` / `get_global_override` / `validate_global_override` / `save_global_override`：读取教程与当前覆写、真内核 `mihomo -t` 预检并保存全局覆写
- `check_app_update` / `check_core_update`：检查 Mio 客户端与 Mihomo 内核更新
- `export_backup` / `inspect_backup` / `import_backup`：导出/预览/导入配置备份（支持 AES-256-GCM 加密，自动保护本机运行态配置）
- `test_webdav` / `push_webdav` / `pull_webdav_inspect`：测试连通性、推送或拉取预览 WebDAV 云同步备份

---

## 4. YAML 全局覆写规范速查

- **Map 递归深度合并**：嵌套对象（`dns`、`tun`、`sniffer`、`hosts`、`experimental`）逐键深度合并；显式设为 `null` 可删除键。
- **7 个专用列表操作符**（合并后自动剥离，不会污染 Mihomo YAML）：
  - `prepend-rules` / `append-rules`（自动插在末尾 `MATCH,...` 之前）
  - `prepend-proxies` / `append-proxies`
  - `prepend-proxy-groups` / `append-proxy-groups`
  - `append-fake-ip-filter`
- **受保护字段**：`external-controller*`、`secret`、`__mio_probe_in`、`__MioProbe`、`__MioRelay_*` 自动忽略并告警。
- **悬空 `use:` 自动兼容**：即使历史覆写中引用了已停用订阅或切到单订阅模式时缺少对应 `proxy-providers`，Mio 也会自动剥离无效 provider / 按 `filter` 转换匹配顶层 `proxies:` / 无匹配时兜底 `DIRECT`，绝不阻断热重载或内核启动。
- **防 Alias Bomb**：禁用 `&anchor` / `*alias` / `<<:` 锚点合并语法。
