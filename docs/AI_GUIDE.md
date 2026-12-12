# Mio AI 操作指南（面向 AI Agent / Coding Assistant / CLI 自动化）

> 本文档专供 AI 工具（Claude Code / Codex / Cursor / Antigravity / 自定义 Agent）阅读与调用。
> 若已连接到运行中的 Mio 实例，**请优先调用 `GET /api/ai-guide`** 获取当前实例的真实端口、当前活跃策略组名称与运行态摘要（加 `?section=yaml` 可只拉取 YAML 全局覆写教程）。

---

## 1. 端口架构与选型决策（首要原则）

Mio 基于 Mihomo Meta 内核，运行时存在**两类不同的 HTTP 控制端口**，切勿混淆：

| 服务 / 端口 | 默认地址 | 鉴权头 | 适用操作 |
| :--- | :--- | :--- | :--- |
| **Mio 控制 API（桌面端）** | `http://127.0.0.1:19198/api/*`（默认关闭，需在「设置 → 高级与调试」开启） | `Authorization: Bearer <localApiToken>` | **一切持久化修改与高级诊断**（订阅、规则、策略组、链式节点、YAML 全局覆写、路由模拟、出口与 AI 解锁检测、系统代理/TUN 开关） |
| **Mio 控制 API（OpenWrt）** | `http://<router-ip>:9098/api/*` | 若设密码先 `POST /api/auth/login` 换 `token` 再带 `Authorization: Bearer <token>`；若未设密码，无请求体的变更请求需带 `-H "X-Mio-Client: 1"` | 与桌面端共用同一套 `/api/*` 契约，额外提供局域网设备分流与路由器日志 |
| **Mihomo 外部控制接口** | `http://127.0.0.1:19097/*`（仅内核所在主机回环） | `Authorization: Bearer <controllerSecret>` | **只读实时观测与内核流式接口**（`/dns/query`、`/rules`、`/proxies`、`/connections`、`/logs`、`/traffic`；OpenWrt 仅限路由器 SSH 本机访问） |
| **混合代理流量入口** | `127.0.0.1:7897` | 无 | HTTP / SOCKS5 代理流量转发入口 |
| **内部静默探针端口** | `127.0.0.1:19098`（自动避让） | 内部 `__mio_probe_in` | Mio 内部单节点出口与 AI/流媒体解锁检测专用，请勿直接占用 |

### AI 操作铁律
1. **持久化配置一律走 Mio 控制 API (`:19198` / `:9098`)**：直接向 Mihomo (`:19097`) 发 `PATCH /configs` 等写请求仅改内存态，Mio 下次重载配置会覆盖掉。
2. **禁止直接手改 `runtime/config.yaml`**：该文件每次启动/重载由 Mio 根据 `config.json` 重新生成；需要自定义 Mihomo 底层字段时，务必使用 **YAML 全局覆写**（`/api/override`）。
3. **写覆写前先读再测再存**：修改 YAML 全局覆写必须按 `GET /api/override` → 合并编辑 → `POST /api/override/validate`（真实 `mihomo -t` 校验）→ `PUT /api/override` 执行。
4. **不确定策略组名称时，不要瞎猜**：先调用 `GET /api/ai-guide` 或 `GET /api/proxies` 拿到当前实例的准确组名（例如多合一模式默认有 `Proxy 节点选择`、`AI 服务`、`Streaming 流媒体` 等，单订阅模式沿用订阅原生组名）。

---

## 2. 四端配置目录与凭证位置（只读排障参考）

| 平台 | 数据目录 (`KAZE_DATA_DIR` 可覆盖) | 核心文件 |
| :--- | :--- | :--- |
| **Linux** | `~/.config/kaze/` | `config.json`、`runtime/config.yaml`、`runtime/providers/*.yaml` |
| **macOS** | `~/Library/Application Support/kaze/` | 同上 |
| **Windows** | `%APPDATA%\kaze\` | 同上 |
| **OpenWrt** | `/etc/kaze/` | 同上 |

- `config.json` 中 `settings.localApiEnabled`、`settings.localApiPort`、`settings.localApiToken` 控制桌面端本地 API；`settings.controllerPort`、`settings.controllerSecret` 控制 Mihomo 外部控制接口。
- 出于安全边界，通过外部 HTTP API 请求 `GET /api/state` 时，Mio 会自动将 `webdav.password` 与 `settings.localApiToken` 脱敏为 `"********"`。
- 桌面端本地 API 默认强校验回环 `Host` 头与 `Sec-Fetch-Site`（拒绝跨站浏览器请求），请使用 `curl` / HTTP 客户端直接访问 `http://127.0.0.1:<port>/api/...`。

---

## 3. Mio 控制 API 完整接口清单

### 3.1 自描述与健康检查
| 方法 | 路径 | 鉴权 | 说明 |
| :--- | :--- | :--- | :--- |
| `GET` | `/api/health` | 无需（仅桌面端） | 返回 `{"ok":true,"app":"mio","version":"..."}` |
| `GET` | `/api/ai-guide` | Bearer | 返回 `text/markdown; charset=utf-8` 实时完整 AI 操作手册（含当前端口、活跃策略组与 YAML 教程） |
| `GET` | `/api/ai-guide?section=yaml` | Bearer | 仅输出当前实例专属的 YAML 全局覆写编写教程（Markdown） |

### 3.2 状态、连接、日志与诊断
| 方法 | 路径 | 请求体 / 参数 | 说明 |
| :--- | :--- | :--- | :--- |
| `GET` | `/api/state` | — | 获取完整 `AppStateSnapshot`（配置 + 内核状态，已脱敏敏感密码） |
| `GET` | `/api/proxies` | — | 获取策略组、当前选中节点、实时延迟与全量节点池 |
| `GET` | `/api/traffic` | — | 获取实时上下行速率（字节/秒） |
| `GET` | `/api/connections` | — | 获取活跃连接列表与总流量 |
| `DELETE` | `/api/connections` | — | 断开全部活跃连接（`DELETE /api/connections/{id}` 断开单条） |
| `GET` | `/api/logs` | — | 获取客户端与内核近期日志（`DELETE /api/logs` 清空） |
| `GET` | `/api/generated-yaml` | — | 返回 JSON `{"yaml": "..."}`，查看当前实际生成的完整 `runtime/config.yaml` |
| `POST` | `/api/diagnostics/route-test` | `{"target":"chatgpt.com","processName":"","sourceIp":""}` | 离线路由分流模拟：精确返回命中层级、规则、解析链与最终落地节点 |
| `POST` | `/api/diagnostics/probe-node` | `{"nodeName":"节点名"}` | 静默探测单节点出口 IP、归属地、ASN、住宅/机房属性及 OpenAI/Claude/Gemini/Netflix/Disney+/YouTube 解锁状态（不打断当前全局线路） |

### 3.3 内核、代理模式、测速与系统开关
| 方法 | 路径 | 请求体 | 说明 |
| :--- | :--- | :--- | :--- |
| `POST` | `/api/core/start` / `stop` / `restart` / `clear-cache` | — | 启停/重启 Mihomo 内核或清理 Fake-IP 缓存 |
| `POST` | `/api/mode` | `{"mode":"rule" \| "global" \| "direct"}` | 切换分流模式并持久化 |
| `POST` | `/api/proxies/select` | `{"group":"AI 服务","proxy":"节点名"}` | 切换指定策略组的出站节点 |
| `POST` | `/api/proxies/test-group` | `{"group":"AI 服务"}` | 测速整个策略组 |
| `POST` | `/api/proxies/test-node` | `{"proxy":"节点名"}` | 测速单个节点 |
| `POST` | `/api/system-proxy`（仅桌面端） | `{"enabled":true}` | 开关操作系统代理 |
| `POST` | `/api/tun` | `{"enabled":true}` | 开关 TUN 虚拟网卡 / OpenWrt 透明代理（桌面端仅在已具备权限时生效，不弹窗） |

### 3.4 订阅、策略组、规则、链式节点与局域网设备
| 方法 | 路径 | 请求体 / 说明 |
| :--- | :--- | :--- |
| `POST` | `/api/subscriptions/import-url` | `{"url":"https://...","name":"可选名称"}` |
| `POST` | `/api/subscriptions/{id}/toggle` | `{"enabled":true}` |
| `POST` | `/api/subscriptions/{id}/activate` | 单订阅模式下切换激活订阅 |
| `POST` | `/api/subscriptions/{id}/refresh` | 刷新单个订阅（`POST /api/providers/refresh` 刷新全部） |
| `POST` | `/api/rules/save` | 新增/编辑置顶手动规则：`{"id":"","ruleType":"DOMAIN-SUFFIX","payload":"example.com","action":"DIRECT","enabled":true,"comment":"备注","noResolve":false}` |
| `POST` | `/api/rules/{id}/toggle` | `{"enabled":true}` |
| `DELETE` | `/api/rules/{id}` | 删除手动规则 |
| `GET` | `/api/rule-providers` | 查看内置规则集列表（桌面端另支持 `GET /api/rule-providers/{name}/entries?q=&offset=0&limit=50` 与 `GET /api/rule-providers/search?q=example.com`） |
| `POST` | `/api/proxy-groups/save` | 新增/编辑策略组（`DELETE /api/proxy-groups/{id}` 删除） |
| `POST` | `/api/custom-nodes/parse` | 解析节点 URI 或住宅代理文本：`{"input":"vless://... 或 ip:port:user:pass"}` |
| `POST` | `/api/custom-nodes` | 保存自建/链式落地节点（支持 `dialerProxy` 前置中转与 `targetGroups` 注入目标组） |
| `GET` / `POST` / `DELETE` | `/api/lan-devices`、`/api/device-policies`（仅 OpenWrt） | 查询局域网设备与设置最高优先级设备分流策略 |

### 3.5 YAML 全局覆写
| 方法 | 路径 | 请求体 | 说明 |
| :--- | :--- | :--- | :--- |
| `GET` | `/api/override` | — | 读取当前 `{"enabled":bool,"yaml":"..."}` |
| `POST` | `/api/override/validate` | `{"enabled":true,"yaml":"..."}` | **预检校验**：检查 YAML 语法、合并结构，并在有内核时执行真实 `mihomo -t` |
| `PUT` | `/api/override` | `{"enabled":true,"yaml":"..."}` | 自动先跑 `mihomo -t` 校验，通过后保存并热重载；失败则拒绝保存并保持原配置 |

---

## 4. 高频排查与操作配方（Copy-Paste `curl`）

```bash
export MIO_API="http://127.0.0.1:19198/api"
export MIO_TOKEN="mio-你的令牌"

# 1. 拉取当前实例实时 AI 指南（含真实策略组名与端口）
curl -sS "$MIO_API/ai-guide" -H "Authorization: Bearer $MIO_TOKEN"

# 2. 排查某域名为什么走错线路（路由模拟）
curl -sS -X POST "$MIO_API/diagnostics/route-test" \
  -H "Authorization: Bearer $MIO_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"target":"claude.ai"}'

# 3. 静默检测某节点出口 IP 与 ChatGPT/Claude/Gemini/Netflix 解锁情况
curl -sS -X POST "$MIO_API/diagnostics/probe-node" \
  -H "Authorization: Bearer $MIO_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"nodeName":"🇺🇸 US-01"}'

# 4. 添加一条最高优先级手动规则（强制直连或走 AI 服务）
curl -sS -X POST "$MIO_API/rules/save" \
  -H "Authorization: Bearer $MIO_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"id":"","ruleType":"DOMAIN-SUFFIX","payload":"corp.internal","action":"DIRECT","enabled":true,"comment":"公司内网直连","noResolve":false}'

# 5. 安全校验并写入 YAML 全局覆写
curl -sS -X POST "$MIO_API/override/validate" \
  -H "Authorization: Bearer $MIO_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"enabled":true,"yaml":"hosts:\n  nas.home: 192.168.1.10\nappend-rules:\n  - AND,((NETWORK,UDP),(DST-PORT,443)),REJECT\n"}'
```

---

## 5. Mihomo 外部控制接口（默认 `127.0.0.1:19097`）速查

> 适用于实时只读观测与 DNS 解析排障；认证头为 `Authorization: Bearer <controllerSecret>`（可在 `GET /api/state` 的 `config.settings.controllerSecret` 读取）。

```bash
export CORE_API="http://127.0.0.1:19097"
export CORE_SECRET="kaze-你的内核密钥"

# 1. 测试内核对某域名的实时 DNS 解析
curl -sS "$CORE_API/dns/query?name=chatgpt.com&type=A" -H "Authorization: Bearer $CORE_SECRET"

# 2. 查看内核当前加载的所有路由规则
curl -sS "$CORE_API/rules" -H "Authorization: Bearer $CORE_SECRET"

# 3. 查看内核当前活跃连接原始 JSON
curl -sS "$CORE_API/connections" -H "Authorization: Bearer $CORE_SECRET"
```

---

## 6. YAML 全局覆写编写规范

Mio 在每次生成 `runtime/config.yaml`（多合一模式 & 单订阅模式均生效）的最后阶段执行「YAML 全局覆写」：

### 6.1 合并语义
1. **根节点必须是 Mapping（键值对）**；空内容或纯注释视为无操作。
2. **递归深度合并（Deep Merge）**：`dns`、`tun`、`sniffer`、`hosts`、`experimental`、`profile` 等嵌套对象会逐键合并，未声明的子键保留 Mio 默认值。
3. **显式删除键**：将任意字段值设为 `null` 可从合并结果中移除该键。
4. **7 个专用列表操作符**（合并后自动从最终 YAML 剥离，不污染 Mihomo）：
   - `prepend-rules`：插入到 `rules` 最顶部（自动去重）；
   - `append-rules`：**智能插入到末尾 `MATCH,...` 兜底规则之前**，确保追加规则真实生效；
   - `prepend-proxies` / `append-proxies`：向顶层 `proxies` 前置/追加节点；
   - `prepend-proxy-groups` / `append-proxy-groups`：向顶层 `proxy-groups` 前置/追加策略组；
   - `append-fake-ip-filter`：向 `dns.fake-ip-filter` 追加域名模式并自动去重。

### 6.2 受保护字段（禁止覆写）
- `external-controller`、`secret`、`external-controller-tls`、`external-controller-unix`、`external-controller-pipe`、`external-controller-cors`：由 Mio 设置页托管，覆写时自动忽略并输出告警，防止控制面失联或越权暴露。
- `__mio_probe_in`、`__MioProbe`、`__MioRelay_*`：Mio 内部单节点出口探针与链式代理中转组专用，覆写时自动忽略。
- 出于防 YAML 内存放大攻击（Alias Bomb）安全策略，全局覆写禁用 `&anchor` / `*alias` / `<<:` 锚点合并语法。

### 6.3 常用完整示例

```yaml
# 自定义 DoH DNS + 静态 Hosts + Fake-IP 绕过 + 屏蔽 QUIC (UDP 443)
dns:
  default-nameserver:
    - 223.5.5.5
    - 119.29.29.29
  nameserver:
    - https://dns.alidns.com/dns-query
    - https://doh.pub/dns-query
hosts:
  nas.home: 192.168.1.10
append-fake-ip-filter:
  - "+.corp.internal"
prepend-rules:
  - DOMAIN-SUFFIX,corp.internal,DIRECT
append-rules:
  - AND,((NETWORK,UDP),(DST-PORT,443)),REJECT
```
