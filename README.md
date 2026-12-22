<div align="center">
  <img src="src/assets/mio-logo.png" alt="Mio Logo" width="92" height="92" />
  <h1>Mio</h1>
  <p><strong>轻量、现代、跨平台的 Mihomo（Clash.Meta）桌面与 OpenWrt 路由器全端代理客户端</strong></p>
  <p>基于 Rust · Tauri v2 · React 19 · TypeScript · Axum 构建，一套共享核心同时驱动三端桌面与路由器透明代理</p>

  <p>
    <a href="https://github.com/zhiyang66/mio/releases"><img src="https://img.shields.io/github/v/release/zhiyang66/mio?style=flat-square&color=2563eb&label=Release" alt="Latest Release" /></a>
    <a href="https://github.com/zhiyang66/mio/actions/workflows/release.yml"><img src="https://img.shields.io/github/actions/workflow/status/zhiyang66/mio/release.yml?style=flat-square&label=CI%20Build" alt="CI Build" /></a>
    <img src="https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux%20%7C%20OpenWrt-0ea5e9?style=flat-square" alt="Platforms" />
    <img src="https://img.shields.io/badge/Core-Mihomo%20Meta-7c3aed?style=flat-square" alt="Mihomo Meta" />
    <img src="https://img.shields.io/badge/Stack-Rust%20%C2%B7%20Tauri%20v2%20%C2%B7%20React%2019-f97316?style=flat-square" alt="Tech Stack" />
  </p>

  <p>
    <a href="#核心特性">核心特性</a> ·
    <a href="#全平台能力矩阵">平台矩阵</a> ·
    <a href="#系统架构">系统架构</a> ·
    <a href="#下载与安装">下载安装</a> ·
    <a href="#ai-接入与-yaml-全局覆写">AI 与覆写</a> ·
    <a href="#本地开发与构建">开发构建</a> ·
    <a href="CHANGELOG.md">更新日志</a>
  </p>
</div>

---

## 核心特性

### 1. 多订阅池编排、链式代理与全球节点雷达
- **多合一合并、单订阅独占 & 指定代理组轮询更新**：支持远程订阅链接（自动识别机场名、解析 `Subscription-Userinfo` 响应头及 YAML 信息节点展示流量进度条与到期天数）与本地 YAML 拖拽导入；新增或更新远程订阅可按需选择 **自动 / 仅直连（`DIRECT`）/ 指定代理组（复用 `__MioProbe` 隔离通道按「活跃优先 → 低延迟优先」逐节点轮询直到拉取成功即停，全程不打断现有连接）/ 指定单个节点**；自动合并订阅 `hosts` 映射，按「主力 / 备用」编排双层 `fallback + url-test` 自动容灾。
- **小白友好链式代理（`dialer-proxy`）与独立节点导入**：三步可视化向导支持从已有订阅克隆落地节点，或直接粘贴 `vless://`（含 Reality/XTLS）、`vmess://`、`trojan://`、`ss://`、`hy2://`、`socks5://`、`http://` 与 `ip:port:user:pass` 住宅代理，自动生成防自循环隐藏中转组 `__MioRelay_N`。
- **3D 矢量全球节点雷达 & 单节点静默解锁探测**：离线内置 Natural Earth 110m 全球 176 国 3D 球面矢量地球（`worldGlobeGeo.json`），采用左满屏交互式 3D 地球 + 右可收起节点态势面板双栏驾驶舱，支持 6 套主题光照、活跃国家轮廓染色、默认开启的实时代理流量大圆飞线、文字标签/光点/国家板块三合一点击聚焦与全量/分地区流式测速；同时支持通过隔离回环探针通道（`__mio_probe_in` + `__MioProbe`）静默探测任意单节点的真实出口 IP、归属地、ASN、住宅倾向及 **OpenAI / Claude / Gemini / YouTube / Netflix / Disney+** 解锁状态，全程不切换、不打断当前上网线路。

### 2. 四层规则引擎、内置规则集与分流模拟诊断
- **清晰优先级模型**：统一按 `① 局域网设备策略（OpenWrt）` → `② 我的手动规则` → `③ 客户端内置规则 / 订阅规则` → `④ 兜底策略` 生效，规则页采用独立 Tab 彻底分离「我的规则」「内置场景规则」「内置规则集」。
- **25 份内置 `.mrs` 规则集 & 十万级高性能查阅**：编译期随包内嵌 `MetaCubeX/meta-rules-dat` 二进制规则集（覆盖 AI 服务含 Antigravity/OpenAI/Claude/Google、流媒体、社交通讯、GitHub、苹果与微软、游戏、广告拦截及国内直连），桌面端支持按需懒解码 + 有界 LRU 缓存跨全量规则集高速检索，并可一键「迁入我的规则」覆写策略。
- **可视化路由流转流水线 & 离线分流模拟诊断**：在规则页输入任意域名、IPv4/IPv6（及桌面进程名 / OpenWrt 设备 IP），实时以多阶段可视化流水线推演命中规则、策略分组链、链式前置中转与最终落地节点并支持一键覆写；连接页活跃/历史/按进程连接同样支持展开路由流转流水线与一键出口解锁探测。

### 3. 实时连接监测、30 天历史流量统计与原生跨端进程管理
- **Rust 后端常驻连接追踪（后台不丢记录）**：桌面端内置 `500ms` 轻量后台连接追踪器与 `300` 条已关闭环形缓冲，即使窗口最小化到托盘或被全屏应用遮挡，也能在零 WebView2 唤醒开销下持续记录最近关闭的连接。
- **30 天轻量历史流量统计**：桌面端与 OpenWrt 双端持久化近 30 天每日上下行流量与 Top 进程/局域网设备/落地节点排行（结合会话总量防短连接漏算），首页以「实时速率曲线 + 历史统计」双栏直观展示并支持今天 / 近 7 天 / 近 30 天切换。
- **任务管理器级「按进程」视图**：Windows 端采用零外部进程开销的原生 `kernel32` FFI（`CreateToolhelp32Snapshot` + `QueryFullProcessImageNameW` + `K32GetProcessMemoryInfo`），Linux 读取 `/proc`，macOS 结合 `ps` 与 `.app` 包祖先折叠，自动聚合子进程/渲染进程并支持一键按域名或进程（`PROCESS-NAME`）建规则。
- **精准噪音收窄与策略断连**：默认仅过滤内核自身、DNS/NTP/mDNS 与局域网广播包，不隐藏真实应用直连；切换策略组节点或变更规则时支持精准断开受影响旧长连接。

### 4. 桌面三端与 OpenWrt 路由器深度原生集成
- **Windows / macOS / Linux 原生系统代理、开机自启与 TUN**：
  - 桌面端内置 **严格路由（`strict-route`）** 开关（Windows 默认开启防物理网卡 IPv6 与 SMHNR 多网卡 DNS 逃逸，开启时自动附带 `route-exclude-address` 保护局域网 NAS/RDP、WSL2、Docker、Tailscale 与 macOS AirDrop）、纯 IP 域名嗅探（`force-dns-mapping` + `parse-pure-ip`）及停核前 `PATCH /configs` 优雅卸载 TUN。
  - Linux 兼容 GNOME / KDE 系统代理、单次 `pkexec` 授权及 `.deb` `postinst` 升级后 TUN 权限自动恢复；macOS 复制可写内核提权避免破坏 `.app` 签名；Windows 原生 WinINet 即时刷新、原生 Win32 注册表开机自启（兼容任务管理器 `StartupApproved` 状态与升级自修复）及 UAC 提权切换 TUN。
- **OpenWrt 路由器完整透明代理方案**：静态 musl 编译单文件服务 `kaze-openwrt`（Axum + `rust-embed` 内嵌完整 Web UI），原生集成 LuCI「服务 → Mio」右侧直嵌与全屏面板、`firewall4 (fw4)` 自动转发与 53 端口 DNS 劫持、旁路由自动适配、Go 内存保护（`GOMEMLIMIT` / `GOGC`）、路由器诊断日志，以及**局域网设备级最高优先级极简分流**（自动发现 DHCP/ARP/活跃设备，一键设为跟随规则/强制直连/强制代理/禁止联网）。

### 5. 加密配置备份、WebDAV 跨端同步与静默双更新体系
- **端到端加密跨端同步**：支持本地 JSON 与 WebDAV（坚果云 / Alist / Nextcloud / 群晖等）一键同步，可选口令启用 **PBKDF2-HMAC-SHA256 + AES-256-GCM** 认证加密，支持差异预览智能合并或完全覆盖，且严格隔离每台设备的本机运行态配置（系统代理、TUN、监听端口、本地 MCP 令牌等），确保电脑与路由器互传零冲突。
- **客户端 / 路由器 / 内核三轨更新**：支持定时自动检查与 GitHub API 403 限流自动切换代理节点（全限流回退直连）；桌面端统一更新缓存至 `updates/`，Windows 端按安装方式自动匹配 `.msi` / `-setup.exe` 实现无黑框静默覆盖升级与自动重启；OpenWrt 端强制 **Fail-Closed SHA256 校验** + 架构冒烟自检 + 原子替换 + `setsid` 回滚看门狗安全自升级；同时支持一键在线升级 `MetaCubeX/mihomo` 内核。

### 6. YAML 全局覆写与全覆盖原生 MCP Server
- **YAML 全局覆写（真内核预检 + 悬空引用自愈）**：支持多合一与单订阅双模式下的嵌套 Map 深度合并、`null` 删键、7 个 `prepend/append` 列表操作符、受保护字段防锁死、防 Alias Bomb 攻击、悬空 `use:` Provider 自动兼容，以及保存前真实 **`mihomo -t`** 校验。
- **全覆盖原生 MCP Server（纯 `POST /mcp`）**：桌面端可选开启 `127.0.0.1:19198/mcp`（OpenWrt 原生位于 `:9098/mcp`），通过标准 **Streamable HTTP / JSON-RPC 2.0** 协议统一暴露每端 65 个原生工具（覆盖内核启停、策略分组创建与编排、订阅导入/代理组轮询更新、自建链式节点、分流规则与内置规则集检索、路由诊断、单节点解锁探测、连接/进程/设备管理、流量统计、YAML 覆写与 WebDAV 备份同步）及 `mio://guide/full`、`mio://guide/yaml`、`mio://state` 资源；桌面端不再暴露冗余 REST `/api/*` 入口，设置页一键复制标准 MCP JSON，全程执行敏感字段脱敏、Bearer 鉴权及 CSRF / `Origin` / DNS Rebinding 防护。

---

## 全平台能力矩阵

| 能力项 | Windows (x64) | macOS (Apple Silicon / Intel) | Linux (x64) | OpenWrt (x86_64 / ARM64) |
| :--- | :---: | :---: | :---: | :---: |
| 托管 Mihomo 内核 & 实时内存监控 | ✅ 原生 Win32 FFI | ✅ `ps` / `setuid` 副本 | ✅ `/proc` + `setcap` | ✅ `procd` + `GOMEMLIMIT` |
| 原生系统代理 | ✅ WinINet 即时刷新 | ✅ `networksetup` | ✅ GNOME / KDE | —（透明代理） |
| TUN 虚拟网卡 / 透明代理 | ✅ Wintun + 严格路由默认开 | ✅ `utunN` + 按需严格路由 | ✅ `kaze-tun` + Polkit | ✅ `kaze-tun` + `fw4` |
| 任务管理器「按进程」& `PROCESS-NAME` | ✅ 原生 `kernel32` FFI | ✅ `.app` + `ppid` 折叠 | ✅ `/proc` 进程树 | —（路由端裁剪） |
| 局域网设备级最高优先级分流 | — | — | — | ✅ DHCP/ARP 自动发现 |
| 后台常驻连接追踪（300 条已关闭缓冲） | ✅ 500ms 后台追踪 | ✅ 500ms 后台追踪 | ✅ 500ms 后台追踪 | 前端实时对比（零额外内存） |
| 30 天轻量历史流量统计 | ✅ 每日 + 进程/节点排行 | ✅ 每日 + 进程/节点排行 | ✅ 每日 + 进程/节点排行 | ✅ 每日 + 设备/节点排行 |
| 规则集内容高速检索 & 一键迁入 | ✅ 懒解码 + LRU | ✅ 懒解码 + LRU | ✅ 懒解码 + LRU | 裁剪以保护小内存路由 |
| 加密备份 / WebDAV 跨端同步 | ✅ | ✅ | ✅ | ✅ |
| 应用 / 内核在线一键升级 | ✅ 后台静默安装重启 | ✅ DMG 升级 | ✅ `.deb` 自动保留 TUN | ✅ SHA256 + 回滚看门狗 |
| 全功能原生 MCP (`POST /mcp`) | ✅ 可选开启 (`:19198`) | ✅ 可选开启 (`:19198`) | ✅ 可选开启 (`:19198`) | ✅ 内置 (`:9098`) + LuCI |

---

## 系统架构

```mermaid
flowchart TB
    UI["React 19 + TypeScript 控制面板<br/>(6 套主题 · 3D 全球节点雷达 · 路由流水线 · 链式代理 · 覆写编辑器)"]

    subgraph Desktop["桌面端 (Tauri v2 · Windows / macOS / Linux)"]
        Tauri["src-tauri<br/>系统托盘 · 原生系统代理 · TUN 提权 · 自启 · 自动安装"]
        LocalAPI["可选本地 MCP Server<br/>127.0.0.1:19198/mcp (Bearer / CSRF / DNS Rebinding 防护)"]
    end

    subgraph Router["OpenWrt 路由器端 (静态 musl 二进制)"]
        Owrt["kaze-openwrt (Axum + rust-embed)<br/>面板鉴权 · LuCI 内嵌 · fw4 透明代理 · 设备分流 · 安全自升级"]
    end

    subgraph Shared["跨端共享核心 (crates/kaze-core)"]
        Service["AppService 统一业务层<br/>订阅/规则/分组/链式节点/加密同步/状态回滚"]
        ConfigGen["config_gen + override_yaml<br/>25 份内嵌 .mrs 规则集 · YAML 深度合并 · mihomo -t 预检"]
        CoreMgr["MihomoManager + Diagnostics<br/>内核生命周期 · 500ms 连接追踪 · 30 天流量统计 · 路由模拟"]
        AIGuide["mcp + ai_guide<br/>原生 Streamable HTTP MCP (POST /mcp) · 动态 Markdown 手册"]
    end

    Mihomo["Mihomo Meta 内核<br/>Mixed(:7897) · TUN(kaze-tun) · Probe(__mio_probe_in) · Controller(:19097)"]

    UI -->|Tauri IPC| Tauri
    UI -->|HTTP REST| Owrt
    LocalAPI --> Service
    Tauri --> Service
    Owrt --> Service
    Service --> ConfigGen
    Service --> CoreMgr
    Service --> AIGuide
    ConfigGen --> Mihomo
    CoreMgr -->|REST / PATCH / Probe| Mihomo
```

---

## 下载与安装

前往 [GitHub Releases](https://github.com/zhiyang66/mio/releases) 下载对应平台安装包：

### 桌面端

| 平台 | 推荐安装包 | 说明 |
| :--- | :--- | :--- |
| **Windows (x64)** | `Mio_*_x64-setup.exe` / `.msi` | 安装即用；开启 TUN 时自动通过 UAC 提权并默认启用严格路由 |
| **macOS (Apple Silicon)** | `Mio_*_aarch64.dmg` | 拖入「应用程序」；如遇未签名提示见下方命令 |
| **macOS (Intel)** | `Mio_*_x64.dmg` | 拖入「应用程序」；如遇未签名提示见下方命令 |
| **Linux (x64)** | `.deb` / `.AppImage` / `.rpm` | Debian/Ubuntu 推荐 `.deb`；兼容 GNOME 与 KDE Plasma |

> **macOS 首次打开提示「已损坏 / 无法验证开发者」时**，在终端执行：
> ```bash
> xattr -cr /Applications/Mio.app
> ```
> 或前往「系统设置 → 隐私与安全性」点击「仍要打开」。

### OpenWrt 路由器端

支持 `x86_64` 软路由及 `aarch64_generic` / `aarch64_cortex-a53` / `aarch64_cortex-a72` ARM64 路由器，在 Releases 下载对应架构的 `mio-openwrt_*.ipk`（或便携 `.tar.gz`）：

```sh
# 上传 .ipk 到路由器 /tmp 目录并安装（安装脚本将自动启用并启动服务）
opkg install /tmp/mio-openwrt_*.ipk

# 如需手动管理服务：
/etc/init.d/kaze status
/etc/init.d/kaze restart
```

安装完成后，可通过以下任一方式访问控制面板（首次运行可在界面一键在线下载对应架构 Mihomo 内核）：
- **LuCI 菜单**：登录 OpenWrt 后台 → **服务 → Mio**（支持右侧直嵌与一键全屏）
- **独立面板**：浏览器直接访问 `http://<路由器IP>:9098`

---

## AI 接入与 YAML 全局覆写

Mio 原生支持让 Claude Code、Codex、Cursor、Antigravity 等 AI 编码/运维助手通过标准 **MCP（Model Context Protocol）** 安全接管全部手动配置与排障操作：

- **纯 MCP 统一接入（Streamable HTTP / JSON-RPC 2.0）**：
  - 桌面端在「设置 → 高级与调试 → 本地 MCP 服务与 AI 接入」开启后直接提供 `POST http://127.0.0.1:19198/mcp`（不再暴露旧版桌面 REST `/api/*` 入口）；OpenWrt 端原生提供 `POST http://<路由器IP>:9098/mcp`。
  - 点击 **复制 MCP JSON** 一键贴入 AI 客户端，即可获得覆盖全部手动操作的 **每端 65 个原生 MCP 工具**（含原生 `save_proxy_group` 指定节点建组、`set_subscription_update_proxy` / `refresh_subscription` 代理组轮询更新订阅、`save_custom_node` 链式代理、`save_rule` 分流规则、`test_route` 路由模拟、`probe_node_exit` 静默解锁探测、`save_global_override` 全局覆写等）与 3 份实时动态 MCP Resources（`mio://guide/full`、`mio://guide/yaml`、`mio://state`）。
- **实时动态知识与静态手册**：AI 连接后可直接读取 `mio://guide/full` 与 `mio://guide/yaml` 获取当前实时端口、运行模式、活跃策略组与覆写规范；仓库静态参考文档请查阅 [docs/AI_GUIDE.md](docs/AI_GUIDE.md) 及面向 Agent 的精简索引 [llms.txt](llms.txt)。

---

## 项目目录结构

```text
.
├── crates/kaze-core/          # 桌面端与 OpenWrt 共享 Rust 核心库
│   ├── rulesets/              # 25 份编译期内嵌 MetaCubeX .mrs 二进制规则集
│   └── src/
│       ├── config_gen.rs      # Mihomo YAML 生成（多合一 / 单订阅 / TUN / 设备策略）
│       ├── override_yaml.rs   # YAML 全局覆写深度合并引擎 + mihomo -t 预检
│       ├── mihomo.rs          # 内核托管生命周期 + 500ms 连接追踪环形缓冲
│       ├── service.rs         # 平台无关 AppService 状态管理与原子回滚
│       ├── diagnostics.rs     # 离线四层分流模拟 + 单节点出口/AI 解锁探针
│       ├── sync.rs            # PBKDF2 + AES-256-GCM 加密备份与 WebDAV 同步
│       ├── sysproc.rs         # Win32 FFI / Linux /proc / macOS 跨端进程树聚合
│       ├── mrs.rs             # 纯 Rust .mrs 懒解码、LRU 缓存与十万级检索
│       ├── node_uri.rs        # 多协议节点分享链接解析与链式代理构建
│       ├── updater.rs         # 限流切节点双更新引擎与统一更新缓存目录
│       ├── traffic_stats.rs   # 30 天轻量历史流量持久化与 Top 应用/设备/节点统计
│       ├── mcp.rs             # 跨端原生 Streamable HTTP / JSON-RPC 2.0 MCP Server
│       └── ai_guide.rs        # 动态 Markdown AI 文档生成器
├── src-tauri/                 # Tauri v2 桌面端宿主
│   ├── scripts/deb-postinst.sh # Linux .deb 安装后自动恢复已授权机器 TUN 权限
│   └── src/
│       ├── lib.rs             # Tauri Commands、双向系统托盘与生命周期管理
│       ├── sysproxy.rs        # 三端原生系统代理与 TUN 免密/UAC 授权
│       ├── local_api.rs       # 桌面端可选纯 MCP Server (127.0.0.1:19198/mcp)
│       ├── desktop_updater.rs # 桌面三端安装包校验、Windows 后台静默升级与重启
│       └── autostart.rs       # 三端开机自启管理（Windows 原生 Win32 注册表 + 启动自修）
├── openwrt/                   # OpenWrt 静态 musl Web 服务、UCI/procd/LuCI 集成
│   ├── files/                 # LuCI 视图、init.d 脚本、UCI 默认配置
│   └── server/src/            # Axum 路由、fw4 透明代理、设备分流与安全自升级
├── src/                       # React 19 + TypeScript 前端界面（3D 球面雷达 GlobeView · 路由流水线 RoutePipeline）
├── docs/AI_GUIDE.md           # 完整 AI 运维接口与 YAML 覆写参考手册
├── llms.txt                   # 面向 LLM / AI Agent 的精简项目索引
└── scripts/                   # Mihomo 内核下载、OpenWrt .ipk 打包与世界地图生成脚本
```

---

## 本地开发与构建

### 1. 环境要求
- **Node.js** `>= 20` & **npm**
- **Rust** `stable` 工具链（含 `cargo`）
- Linux 构建桌面端需安装 Tauri 系统依赖：`libwebkit2gtk-4.1-dev`、`libappindicator3-dev`、`librsvg2-dev`、`patchelf`、`libfuse2`

### 2. 下载对应平台的 Mihomo 内核

由于 `mihomo` 二进制单文件体积较大未提交到仓库，克隆后先执行脚本拉取最新版内核至 `src-tauri/binaries/`：

```bash
./scripts/download-mihomo.sh                              # 自动识别当前系统与架构
./scripts/download-mihomo.sh aarch64-apple-darwin         # macOS Apple Silicon
./scripts/download-mihomo.sh x86_64-apple-darwin          # macOS Intel
./scripts/download-mihomo.sh x86_64-pc-windows-msvc       # Windows x64
./scripts/download-mihomo.sh x86_64-unknown-linux-gnu     # Linux x64
```

### 3. 启动开发模式

```bash
npm install
npm run tauri dev
```

### 4. 构建、全量测试与发布

```bash
# 前端类型检查与生产构建
npm run build

# 全量 Rust 单元测试（含真实 mihomo -t 校验、内核生命周期、加密同步、纯 MCP 安全防护与 OpenWrt 鉴权）
cargo test --manifest-path crates/kaze-core/Cargo.toml
cargo test --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path openwrt/server/Cargo.toml

# 本地打包桌面端安装包
npm run tauri build

# 推送版本标签触发 GitHub Actions 全平台（Windows / macOS / Linux / OpenWrt）自动构建与 Release
git tag -a v1.2.7 -m "发布 v1.2.7"
git push origin v1.2.7
```

---

## 致谢与声明

- 核心代理引擎与二进制规则集由 [MetaCubeX/mihomo](https://github.com/MetaCubeX/mihomo) 与 [MetaCubeX/meta-rules-dat](https://github.com/MetaCubeX/meta-rules-dat) 强力驱动。
- 桌面跨端框架基于 [Tauri v2](https://v2.tauri.app/)，离线世界地图轮廓数据源自 [Natural Earth](https://www.naturalearthdata.com/)。
- 本项目仅供网络调试、学习研究与合规网络管理使用，请严格遵守当地法律法规。
