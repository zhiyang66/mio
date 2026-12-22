import { Suspense, lazy, useEffect, useState } from "react";
import {
  AlertCircle,
  BookOpen,
  Bot,
  Check,
  Code2,
  Copy,
  Download,
  Eye,
  EyeOff,
  FileCode2,
  FolderOpen,
  Globe,
  KeyRound,
  Loader2,
  Palette,
  Plus,
  RefreshCw,
  RotateCcw,
  Shield,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  Terminal,
  X,
} from "lucide-react";
import { api, getRuntimeInfo } from "../lib/api";
import { normalizeTheme, THEME_OPTIONS } from "../lib/themes";
import { formatCoreVersion } from "../lib/format";
import type {
  AppSettings,
  AppStateSnapshot,
  AppUpdateInfo,
  CoreStatus,
  CoreUpdateInfo,
  EnvironmentCheckItem,
  GlobalOverrideConfig,
  LocalApiStatus,
  RuntimeMode,
  ThemeMode,
  WebDavSyncConfig,
} from "../types";
import { BackupSyncCard } from "./BackupSyncCard";
const GlobalOverrideModal = lazy(() =>
  import("./GlobalOverrideModal").then((m) => ({ default: m.GlobalOverrideModal }))
);
import { HelpTip } from "./HelpTip";
const MarkdownView = lazy(() =>
  import("./MarkdownView").then((m) => ({ default: m.MarkdownView }))
);
import { Modal } from "./Modal";
import { SelectMenu } from "./SelectMenu";
import { SlidingTabs } from "./SlidingTabs";
import { ChunkErrorBoundary } from "./ChunkErrorBoundary";

export type SettingsTab = "general" | "proxy" | "tun" | "advanced" | "updates";

interface SettingsViewProps {
  initialTab?: SettingsTab;
  settings: AppSettings;
  webdav?: WebDavSyncConfig;
  globalOverride?: GlobalOverrideConfig;
  core: CoreStatus;
  runtimeMode?: RuntimeMode;
  busyTun: boolean;
  busyAutostart: boolean;
  appUpdate: AppUpdateInfo | null;
  coreUpdate: CoreUpdateInfo | null;
  checkingAppUpdate: boolean;
  checkingCoreUpdate: boolean;
  upgradingCore: boolean;
  onUpdateSettings: (next: AppSettings) => Promise<boolean> | void;
  onApplySnapshot?: (snap: AppStateSnapshot) => void;
  onToast?: (msg: string, isError?: boolean) => void;
  onSelectTheme: (theme: ThemeMode) => void;
  onNotifyError: (msg: string) => void;
  onCopyText?: (text: string, label: string) => void;
  onToggleTun: (enable: boolean) => void;
  onToggleAutostart: (enable: boolean) => void;
  onGrantTun: () => void;
  onCheckAppUpdate: () => void;
  onOpenUpdateModal: () => void;
  onCheckCoreUpdate: () => void;
  onUpgradeCore: () => void;
  onOpenLogs: () => void;
  onOpenConfigDir: () => void;
  onInspectGeneratedYaml: () => void;
  onRequestRestartCore: () => void;
  onRequestClearCache: () => void;
}

const DEFAULT_BYPASS_DOMAINS = [
  "localhost",
  "127.0.0.0/8",
  "10.0.0.0/8",
  "172.16.0.0/12",
  "192.168.0.0/16",
  "*.local",
];

const TEST_URL_PRESETS = [
  { label: "Google 204", url: "https://www.gstatic.com/generate_204" },
  { label: "Cloudflare 204", url: "https://cp.cloudflare.com/generate_204" },
  { label: "GitHub 204", url: "https://github.com/favicon.ico" },
  { label: "Apple 连通", url: "http://captive.apple.com/hotspot-detect.html" },
];

export function SettingsView({
  initialTab,
  settings,
  webdav,
  globalOverride,
  core,
  runtimeMode = "desktop",
  busyTun,
  busyAutostart,
  appUpdate,
  coreUpdate,
  checkingAppUpdate,
  checkingCoreUpdate,
  upgradingCore,
  onUpdateSettings,
  onApplySnapshot,
  onToast,
  onSelectTheme,
  onNotifyError,
  onCopyText,
  onToggleTun,
  onToggleAutostart,
  onGrantTun,
  onCheckAppUpdate,
  onOpenUpdateModal,
  onCheckCoreUpdate,
  onUpgradeCore,
  onOpenLogs,
  onOpenConfigDir,
  onInspectGeneratedYaml,
  onRequestRestartCore,
  onRequestClearCache,
}: SettingsViewProps) {
  const isOpenWrt = runtimeMode === "openwrt";

  const [activeTab, setActiveTab] = useState<SettingsTab>(initialTab ?? "general");
  useEffect(() => {
    if (initialTab) setActiveTab(initialTab);
  }, [initialTab]);
  const [mixedPort, setMixedPort] = useState(String(settings.mixedPort));
  const [controllerPort, setControllerPort] = useState(String(settings.controllerPort));
  const [localApiPort, setLocalApiPort] = useState(String(settings.localApiPort ?? 19198));
  const [localApiStatus, setLocalApiStatus] = useState<LocalApiStatus | null>(null);
  const [showApiToken, setShowApiToken] = useState(false);
  const [showCoreSecret, setShowCoreSecret] = useState(false);
  const [rotatingToken, setRotatingToken] = useState(false);
  const [togglingOverride, setTogglingOverride] = useState(false);
  const [overrideModalOpen, setOverrideModalOpen] = useState(false);
  const [aiGuideModalOpen, setAiGuideModalOpen] = useState(false);
  const [aiGuideMd, setAiGuideMd] = useState("");
  const [loadingAiGuide, setLoadingAiGuide] = useState(false);
  const [testUrlDraft, setTestUrlDraft] = useState(settings.testUrl);
  const interval = settings.urlTestInterval ?? 3600;
  const [intervalDraft, setIntervalDraft] = useState(String(interval));
  const [envChecks, setEnvChecks] = useState<EnvironmentCheckItem[]>([]);
  const [extraExcludeInput, setExtraExcludeInput] = useState("");
  const [keepNodeInput, setKeepNodeInput] = useState("");
  useEffect(() => setIntervalDraft(String(interval)), [interval]);

  useEffect(() => {
    if (activeTab !== "tun" || core.tunPermission.platform !== "windows") return;
    let current = true;
    const check = () => {
      void api.getEnvironmentChecks()
        .then((items) => { if (current) setEnvChecks(items); })
        .catch(() => {
          if (current) {
            setEnvChecks([
              {
                id: "windows-net-status-partial",
                severity: "info",
                title: "未能完整读取 Windows 环境检查状态",
                detail: "可稍后切换回此页面重试，或按需手动检查移动热点设置。",
                fixCommand: null,
              },
            ]);
          }
        });
    };
    check();
    window.addEventListener("focus", check);
    return () => {
      current = false;
      window.removeEventListener("focus", check);
    };
  }, [activeTab, core.tunPermission.platform, settings.enableTun]);
  const [bypassInput, setBypassInput] = useState("");
  const [fakeIpInput, setFakeIpInput] = useState("");

  const effectiveOverride: GlobalOverrideConfig = globalOverride ?? {
    enabled: false,
    yaml: "",
  };
  const overrideLineCount = effectiveOverride.yaml
    .split("\n")
    .filter((l) => l.trim().length > 0).length;
  const localApiEnabled = Boolean(settings.localApiEnabled);
  const localApiAllowLan = Boolean(settings.localApiAllowLan);
  const localApiToken = settings.localApiToken || "";

  useEffect(() => {
    setMixedPort(String(settings.mixedPort));
  }, [settings.mixedPort]);

  useEffect(() => {
    setControllerPort(String(settings.controllerPort));
  }, [settings.controllerPort]);

  useEffect(() => {
    setLocalApiPort(String(settings.localApiPort ?? 19198));
  }, [settings.localApiPort]);

  useEffect(() => {
    if (isOpenWrt || activeTab !== "advanced") return;
    let cancelled = false;
    api
      .getLocalApiStatus()
      .then((st) => {
        if (!cancelled) setLocalApiStatus(st);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [
    isOpenWrt,
    activeTab,
    settings.localApiEnabled,
    settings.localApiPort,
    settings.localApiAllowLan,
  ]);

  useEffect(() => {
    setTestUrlDraft(settings.testUrl);
  }, [settings.testUrl]);

  const commitMixedPort = () => {
    const num = Number(mixedPort);
    if (Number.isInteger(num) && num >= 1024 && num <= 65535) {
      if (num === settings.controllerPort) {
        onNotifyError("混合代理端口不能与外部控制端口冲突");
        setMixedPort(String(settings.mixedPort));
        return;
      }
      if (!isOpenWrt && num === (settings.localApiPort ?? 19198)) {
        onNotifyError("混合代理端口不能与本地 MCP 服务端口冲突");
        setMixedPort(String(settings.mixedPort));
        return;
      }
      if (num !== settings.mixedPort) {
        onUpdateSettings({ ...settings, mixedPort: num });
      }
    } else {
      onNotifyError("混合代理端口需为 1024 ~ 65535 之间的整数");
      setMixedPort(String(settings.mixedPort));
    }
  };

  const commitControllerPort = () => {
    const num = Number(controllerPort);
    if (Number.isInteger(num) && num >= 1024 && num <= 65535) {
      if (num === settings.mixedPort) {
        onNotifyError("外部控制端口不能与混合代理端口冲突");
        setControllerPort(String(settings.controllerPort));
        return;
      }
      if (!isOpenWrt && num === (settings.localApiPort ?? 19198)) {
        onNotifyError("外部控制端口不能与本地 MCP 服务端口冲突");
        setControllerPort(String(settings.controllerPort));
        return;
      }
      if (num !== settings.controllerPort) {
        onUpdateSettings({ ...settings, controllerPort: num });
      }
    } else {
      onNotifyError("外部控制端口需为 1024 ~ 65535 之间的整数");
      setControllerPort(String(settings.controllerPort));
    }
  };

  const commitLocalApiPort = () => {
    const num = Number(localApiPort);
    const current = settings.localApiPort ?? 19198;
    if (Number.isInteger(num) && num >= 1024 && num <= 65535) {
      if (num === settings.mixedPort || num === settings.controllerPort) {
        onNotifyError("本地 MCP 服务端口不能与混合代理端口或 Mihomo 控制端口重复");
        setLocalApiPort(String(current));
        return;
      }
      if (num !== current) {
        onUpdateSettings({ ...settings, localApiPort: num });
      }
    } else {
      onNotifyError("本地 MCP 服务端口需为 1024 ~ 65535 之间的整数");
      setLocalApiPort(String(current));
    }
  };

  const handleToggleOverrideQuick = async () => {
    const nextEnabled = !effectiveOverride.enabled;
    if (nextEnabled && !effectiveOverride.yaml.trim()) {
      setOverrideModalOpen(true);
      return;
    }
    setTogglingOverride(true);
    try {
      const resp = await api.saveGlobalOverride(effectiveOverride.yaml, nextEnabled);
      onApplySnapshot?.(resp.state);
      onToast?.(nextEnabled ? "已开启 YAML 全局覆写并热重载" : "已临时关闭 YAML 全局覆写");
    } catch (err) {
      onNotifyError(String(err));
    } finally {
      setTogglingOverride(false);
    }
  };

  const handleRotateApiToken = async () => {
    setRotatingToken(true);
    try {
      const next = await api.regenerateLocalApiToken();
      onApplySnapshot?.(next);
      onToast?.("已重新生成本地 MCP Token（旧令牌立即失效）");
    } catch (err) {
      onNotifyError(String(err));
    } finally {
      setRotatingToken(false);
    }
  };

  const openAiGuideModal = async () => {
    setAiGuideModalOpen(true);
    setLoadingAiGuide(true);
    try {
      const md = await api.getAiGuide();
      setAiGuideMd(md);
    } catch (err) {
      setAiGuideMd(`加载 AI 文档失败：${String(err)}`);
    } finally {
      setLoadingAiGuide(false);
    }
  };

  const getMcpEndpointUrl = () => {
    const apiPort = settings.localApiPort ?? 19198;
    const openwrtOrigin =
      typeof window !== "undefined" ? window.location.origin : "http://<router-ip>:9098";
    return isOpenWrt ? `${openwrtOrigin}/mcp` : `http://127.0.0.1:${apiPort}/mcp`;
  };

  const buildMcpConfigJson = () => {
    const url = getMcpEndpointUrl();
    const serverCfg: Record<string, unknown> = {
      type: "http",
      url,
    };
    if (!isOpenWrt) {
      serverCfg.headers = {
        Authorization: `Bearer ${localApiToken || "YOUR_LOCAL_API_TOKEN"}`,
      };
    } else if (getRuntimeInfo()?.authRequired) {
      serverCfg.headers = {
        Authorization: "Bearer YOUR_OPENWRT_LOGIN_TOKEN",
      };
    }
    return JSON.stringify(
      {
        mcpServers: {
          mio: serverCfg,
        },
      },
      null,
      2
    );
  };

  const buildAiAccessPrompt = () => {
    const mcpUrl = getMcpEndpointUrl();
    const intro = isOpenWrt
      ? `你正在协助管理 OpenWrt 路由器上运行中的 Mio（Mihomo Meta）代理服务。请统一通过下方原生 MCP Server（Streamable HTTP）操作，切勿直接手改 runtime/config.yaml：`
      : `你正在协助管理本机运行中的 Mio（Mihomo Meta）代理客户端。请统一通过下方原生 MCP Server（Streamable HTTP）操作，切勿直接手改 runtime/config.yaml（含本机控制凭证，仅限可信本地 AI 工具）：`;
    const authBlock = isOpenWrt
      ? getRuntimeInfo()?.authRequired
        ? `- 鉴权头：\`Authorization: Bearer <OpenWrt 面板登录 Token>\`（若尚未登录，可先在路由器面板登录后获取 Token）`
        : `- 鉴权方式：当前未开启路由器管理密码，直接调用 \`POST ${mcpUrl}\` 即可`
      : `- 鉴权请求头：\`Authorization: Bearer ${localApiToken}\``;
    const platformTools = isOpenWrt
      ? `- 路由器专属：\`toggle_tun\`（透明代理）、\`get_lan_devices\`、\`save_device_policy\`、\`delete_device_policy\`、\`get_router_logs\``
      : `- 桌面专属：\`toggle_system_proxy\`、\`toggle_tun\`、\`get_system_processes\`、\`query_ruleset_entries\`、\`search_all_rulesets\``;

    return [
      intro,
      ``,
      `## 一、原生 MCP 接入（覆盖全部手动操作）`,
      `- MCP 端点（Streamable HTTP / JSON-RPC 2.0）：\`POST ${mcpUrl}\``,
      authBlock,
      `- 动态手册资源：优先读取 \`mio://guide/full\`（完整工具清单）与 \`mio://guide/yaml\`（YAML 全局覆写教程），以及 \`mio://state\`（当前脱敏状态）。`,
      ``,
      `## 二、核心 MCP 工具速查`,
      `- 核心与运行态：\`get_state\`、\`start_core\` / \`stop_core\` / \`restart_core\` / \`clear_cache\`、\`set_mode\`、\`get_generated_yaml\`、\`update_settings\``,
      `- 策略分组与测速探测：\`get_proxies\`、\`select_proxy\`、\`test_proxy_delay\` / \`test_group_delay\`、\`save_proxy_group\`（支持 \`selectedNodes\` 指定具体节点）、\`delete_proxy_group\`、\`reorder_proxy_groups\`、\`probe_node_exit\``,
      `- 订阅与自建/链式节点：\`import_url_subscription\`、\`save_subscription\`、\`get_subscription_yaml\` / \`save_subscription_yaml\`、\`set_subscription_update_proxy\`（指定直连/代理组轮询/单节点更新）、\`toggle_subscription\`、\`activate_single_subscription\`、\`refresh_subscription\` / \`refresh_providers\`、\`parse_node_uris\`、\`save_custom_node\` / \`toggle_custom_node\` / \`delete_custom_node\``,
      `- 分流规则与诊断：\`save_rule\`、\`toggle_rule\`、\`delete_rule\`、\`apply_builtin_ruleset\`、\`get_rule_providers\` / \`update_rule_provider\`、\`test_route\``,
      `- 流量、连接与日志：\`get_traffic\`、\`get_traffic_stats\`、\`get_connections\`、\`close_connection\` / \`close_all_connections\`、\`get_logs\``,
      platformTools,
      `- 备份与 YAML 覆写：\`export_backup\` / \`inspect_backup\` / \`import_backup\`、\`test_webdav\` / \`push_webdav\` / \`pull_webdav_inspect\`、\`get_global_override\` → \`validate_global_override\` → \`save_global_override\``,
      ``,
      `## 三、关键操作铁律（避免踩坑）`,
      `- **建策略组与规则一律用原生工具**：需要建专线组或锁定特定节点时，直接调用 \`save_proxy_group\`（传 \`selectedNodes\` 或 \`filter\`）+ \`save_rule\`，**严禁**在 \`save_global_override\` 中硬编码 \`use: [sub-xxxxxxxx]\`（单订阅模式与停用订阅场景下无对应 provider）。`,
      `- **仅在底层 Mihomo 特性需要时才用 YAML 全局覆写**（如自定义 \`dns\` / \`hosts\` / \`sniffer\` / \`tun.mtu\` / 复合规则），且必须按 \`get_global_override\` → \`validate_global_override\`（真实 \`mihomo -t\` 校验）→ \`save_global_override\` 执行。`,
    ].join("\n");
  };

  const commitTestUrl = () => {
    const trimmed = testUrlDraft.trim();
    if (!trimmed) {
      setTestUrlDraft(settings.testUrl);
      return;
    }
    if (!/^https?:\/\/\S+$/i.test(trimmed)) {
      onNotifyError("测速 URL 需以 http:// 或 https:// 开头");
      setTestUrlDraft(settings.testUrl);
      return;
    }
    if (trimmed !== settings.testUrl) {
      onUpdateSettings({ ...settings, testUrl: trimmed });
    }
  };

  const addBypassItem = () => {
    const items = bypassInput
      .split(/[\s,;]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    if (items.length === 0) return;
    const next = Array.from(new Set([...settings.bypassDomains, ...items]));
    setBypassInput("");
    onUpdateSettings({ ...settings, bypassDomains: next });
  };

  const removeBypassItem = (item: string) => {
    onUpdateSettings({
      ...settings,
      bypassDomains: settings.bypassDomains.filter((x) => x !== item),
    });
  };

  const fakeIpExtras = settings.fakeIpFilterExtra ?? [];

  const addFakeIpExtra = () => {
    const items = fakeIpInput
      .split(/[\s,;]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    if (items.length === 0) return;
    const next = Array.from(new Set([...fakeIpExtras, ...items]));
    setFakeIpInput("");
    onUpdateSettings({ ...settings, fakeIpFilterExtra: next });
  };

  const removeFakeIpExtra = (item: string) => {
    onUpdateSettings({
      ...settings,
      fakeIpFilterExtra: fakeIpExtras.filter((x) => x !== item),
    });
  };

  const extraExcludes = settings.extraExcludeKeywords ?? [];
  const keepKeywords = settings.keepNodeKeywords ?? [];

  const dedupKeywords = (existing: string[], incoming: string[]) => {
    const seen = new Set(existing.map((s) => s.toLowerCase()));
    const next = [...existing];
    for (const item of incoming) {
      const key = item.toLowerCase();
      if (!seen.has(key)) {
        seen.add(key);
        next.push(item);
      }
    }
    return next;
  };

  const addExtraExclude = async () => {
    const items = extraExcludeInput
      .split(/[,;，；\n]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    if (items.length === 0) return;
    const next = dedupKeywords(extraExcludes, items);
    if (next.length === extraExcludes.length) {
      setExtraExcludeInput("");
      return;
    }
    const ok = await onUpdateSettings({
      ...settings,
      extraExcludeKeywords: next,
    });
    if (ok !== false) setExtraExcludeInput("");
  };

  const removeExtraExclude = (item: string) => {
    void onUpdateSettings({
      ...settings,
      extraExcludeKeywords: extraExcludes.filter((x) => x !== item),
    });
  };

  const addKeepKeyword = async () => {
    const items = keepNodeInput
      .split(/[,;，；\n]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    if (items.length === 0) return;
    const next = dedupKeywords(keepKeywords, items);
    if (next.length === keepKeywords.length) {
      setKeepNodeInput("");
      return;
    }
    const ok = await onUpdateSettings({
      ...settings,
      keepNodeKeywords: next,
    });
    if (ok !== false) setKeepNodeInput("");
  };

  const removeKeepKeyword = (item: string) => {
    void onUpdateSettings({
      ...settings,
      keepNodeKeywords: keepKeywords.filter((x) => x !== item),
    });
  };

  const enableSniffer = settings.enableSniffer ?? true;
  const tunStrictRoute =
    settings.tunStrictRoute ?? core.tunPermission.platform === "windows";
  const tcpConcurrent = settings.tcpConcurrent ?? true;
  const unifiedDelay = settings.unifiedDelay ?? true;
  const hasAnyUpdate = Boolean(appUpdate?.hasUpdate || coreUpdate?.hasUpdate);

  const tabs: {
    id: SettingsTab;
    label: string;
    icon: typeof Palette;
    dot?: "success" | "primary";
  }[] = [
    { id: "general", label: "常规与外观", icon: Palette },
    { id: "proxy", label: "代理与入口", icon: Globe },
    {
      id: "tun",
      label: isOpenWrt ? "透明代理" : "虚拟网卡",
      icon: Shield,
      dot: settings.enableTun ? "success" : undefined,
    },
    { id: "advanced", label: "高级与调试", icon: SlidersHorizontal },
    {
      id: "updates",
      label: "备份与更新",
      icon: RefreshCw,
      dot: hasAnyUpdate ? "primary" : undefined,
    },
  ];

  return (
    <div className="workspace-inner settings-shell">
      {/* Top Category Tab Bar */}
      <section aria-label="设置分类导航" className="card settings-tab-bar">
        <SlidingTabs
          activeKey={activeTab}
          role="tablist"
          aria-label="设置分类"
          className="seg-tabs settings-tabs-track"
        >
          {tabs.map(({ id, label, icon: Icon, dot }) => {
            const active = activeTab === id;
            return (
              <button
                key={id}
                type="button"
                role="tab"
                aria-selected={active}
                className={`seg-btn ${active ? "active-blue" : ""}`}
                onClick={() => setActiveTab(id)}
              >
                <Icon size={14} />
                <span>{label}</span>
                {dot && (
                  <span
                    className={`settings-tab-dot ${dot} ${active ? "on-active" : ""}`}
                    aria-hidden="true"
                  />
                )}
              </button>
            );
          })}
        </SlidingTabs>

        <span className="settings-bar-meta mono">
          Mio {core.appVersion ? `v${core.appVersion.replace(/^v/i, "")}` : "—"}
        </span>
      </section>

      {/* ① 常规与外观 */}
      {activeTab === "general" && (
        <div key="general" className="settings-panel">
          <div className="settings-group">
            <div className="settings-group-head">
              <h2 className="settings-group-title">外观主题</h2>
              <span className="settings-group-hint">6 套纯净与极简底纹主题，实时无感切换</span>
            </div>
            <section aria-label="外观主题" className="card settings-theme-card">
              <div role="radiogroup" aria-label="界面外观主题" className="setting-theme-grid">
                {THEME_OPTIONS.map((opt) => {
                  const active = normalizeTheme(settings.theme) === opt.id;
                  return (
                    <button
                      key={opt.id}
                      type="button"
                      role="radio"
                      aria-checked={active}
                      className={`theme-option-card settings-theme-tile ${active ? "active" : ""}`}
                      onClick={() => !active && onSelectTheme(opt.id)}
                    >
                      <span
                        className="theme-option-swatch settings-theme-swatch"
                        style={{
                          background: opt.swatchImage
                            ? `url(${opt.swatchImage}) center / cover no-repeat, ${opt.swatchBg}`
                            : opt.swatchBg,
                        }}
                        aria-hidden="true"
                      >
                        <span
                          className="theme-option-dot"
                          style={{ background: opt.swatchAccent }}
                        />
                      </span>
                      <span className="theme-option-meta">
                        <span className="theme-option-name">{opt.label}</span>
                        <span className="theme-option-desc">{opt.desc}</span>
                      </span>
                      {active && <Check size={14} className="theme-option-check" />}
                    </button>
                  );
                })}
              </div>
            </section>
          </div>

          <div className="settings-group">
            <div className="settings-group-head">
              <h2 className="settings-group-title">系统与分流模式</h2>
            </div>
            <section aria-label="系统与分流模式" className="card setting-section">
              <div
                className="setting-row clickable-row"
                onClick={() =>
                  onUpdateSettings({
                    ...settings,
                    useClientRules: !settings.useClientRules,
                  })
                }
              >
                <div className="setting-info">
                  <div className="setting-title">
                    <span>多合一合并模式</span>
                    <span
                      className={`badge ${settings.useClientRules ? "badge-success" : "badge-neutral"}`}
                    >
                      {settings.useClientRules ? "已开启" : "单订阅独占"}
                    </span>
                    <HelpTip
                      title="多合一合并模式"
                      summary="开启后将所有已启用的订阅合并进同一节点池，并使用 25 份客户端内置规则集统一分流；关闭后切换为单订阅独占模式，完整沿用单个机场自带的策略分组与规则。"
                      scenario="多订阅组合使用、希望自定义场景分组与内置规则分流时开启；若更偏好单个机场原生分组与规则可关闭。"
                      recommend="多订阅或开箱即用推荐开启"
                    />
                  </div>
                  <div className="setting-desc">
                    {settings.useClientRules
                      ? "当前启用多订阅节点池合并与客户端内置场景分流"
                      : "当前沿用单个订阅自带分组与规则（我的手动规则仍置顶生效）"}
                  </div>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-label="切换多合一合并模式"
                  aria-checked={settings.useClientRules}
                  className="switch"
                  onClick={(e) => {
                    e.stopPropagation();
                    onUpdateSettings({
                      ...settings,
                      useClientRules: !settings.useClientRules,
                    });
                  }}
                >
                  <span className="switch-thumb" />
                </button>
              </div>

              {!isOpenWrt ? (
                <div
                  className="setting-row clickable-row"
                  style={busyAutostart ? { cursor: "wait" } : undefined}
                  onClick={() => {
                    if (!busyAutostart) onToggleAutostart(!settings.launchAtLogin);
                  }}
                >
                  <div className="setting-info">
                    <div className="setting-title">
                      <span>开机自动启动</span>
                      {settings.launchAtLogin && (
                        <span className="badge badge-success">已开启</span>
                      )}
                    </div>
                    <div className="setting-desc">
                      登录系统后自动启动 Mio 客户端（支持 Linux / macOS / Windows）
                    </div>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={Boolean(settings.launchAtLogin)}
                    disabled={busyAutostart}
                    className="switch"
                    onClick={(e) => {
                      e.stopPropagation();
                      onToggleAutostart(!settings.launchAtLogin);
                    }}
                  >
                    <span className="switch-thumb" />
                  </button>
                </div>
              ) : (
                <div className="setting-row">
                  <div className="setting-info">
                    <div className="setting-title">
                      <span>OpenWrt 路由器自启与 LuCI 入口</span>
                      <span className="badge badge-success">procd 托管</span>
                    </div>
                    <div className="setting-desc mono" style={{ fontSize: 12 }}>
                      /etc/init.d/kaze · 数据目录 {core.dataDir} · 可在 LuCI「服务 → Mio → 服务设置」修改端口与密码
                    </div>
                  </div>
                </div>
              )}
            </section>
          </div>
        </div>
      )}

      {/* ② 代理与入口 */}
      {activeTab === "proxy" && (
        <div key="proxy" className="settings-panel">
          <div className="settings-group">
            <div className="settings-group-head">
              <h2 className="settings-group-title">连接行为</h2>
            </div>
            <section aria-label="连接行为" className="card setting-section">
              <div
                className="setting-row clickable-row"
                onClick={() =>
                  onUpdateSettings({
                    ...settings,
                    autoCloseConnections: !(settings.autoCloseConnections ?? true),
                  })
                }
              >
                <div className="setting-info">
                  <div className="setting-title">
                    <span>变更策略时自动断开旧连接</span>
                    <HelpTip
                      title="变更策略时自动断开旧连接"
                      summary="切换代理节点或修改规则时，自动断开受影响的旧长连接，让新线路立刻生效。切单个分组时只会精准断开该分组的连接，不打断飞书/SSH/下载等直连。"
                      scenario="解决切换节点后网页、AI 对话（WebSocket/gRPC）仍卡在旧失效节点的问题。"
                      recommend="保持开启"
                    />
                  </div>
                  <div className="setting-desc">
                    切换分组节点时精准断开对应连接，确保长连接即时切换新线路
                  </div>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={settings.autoCloseConnections ?? true}
                  className="switch"
                  onClick={(e) => {
                    e.stopPropagation();
                    onUpdateSettings({
                      ...settings,
                      autoCloseConnections: !(settings.autoCloseConnections ?? true),
                    });
                  }}
                >
                  <span className="switch-thumb" />
                </button>
              </div>
            </section>
          </div>

          <div className="settings-group">
            <div className="settings-group-head">
              <h2 className="settings-group-title">本地代理监听</h2>
              <span className="settings-group-hint mono">
                {settings.allowLan ? `0.0.0.0:${settings.mixedPort}` : `127.0.0.1:${settings.mixedPort}`}
              </span>
            </div>
            <section aria-label="本地代理监听" className="card setting-section">
              <div className="setting-row">
                <div className="setting-info">
                  <div className="setting-title">
                    <span>混合代理端口 (Mixed Port)</span>
                    <HelpTip
                      title="混合代理端口"
                      summary="单个端口同时接收 HTTP 与 SOCKS5 代理请求，终端、浏览器或局域网设备只需记住这一个端口号即可接入。"
                      scenario="当默认 7897 端口与其他代理软件冲突时修改（范围 1024~65535）。"
                      recommend="默认 7897"
                    />
                  </div>
                  <div className="setting-desc">单端口同时支持 HTTP 与 SOCKS5 协议</div>
                </div>
                <input
                  type="number"
                  aria-label="混合代理端口"
                  min={1024}
                  max={65535}
                  className="input mono"
                  style={{ width: 112, textAlign: "right" }}
                  value={mixedPort}
                  onChange={(e) => setMixedPort(e.target.value)}
                  onBlur={commitMixedPort}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") e.currentTarget.blur();
                  }}
                />
              </div>

              <div
                className="setting-row clickable-row"
                onClick={() =>
                  onUpdateSettings({ ...settings, allowLan: !settings.allowLan })
                }
              >
                <div className="setting-info">
                  <div className="setting-title">
                    <span>允许局域网连接 (Allow LAN)</span>
                    <HelpTip
                      title="允许局域网连接"
                      summary="开启后代理端口会监听在 0.0.0.0（全部网卡），同一 Wi-Fi 下的手机、平板或其他电脑可手动填入本机 IP 与端口共享代理。"
                      scenario={
                        isOpenWrt
                          ? "路由器模式下建议始终开启，方便局域网设备按需手动接入代理端口。"
                          : "需要给同局域网手机/游戏机共享电脑代理时开启；在公共 Wi-Fi 下建议关闭。"
                      }
                      recommend={isOpenWrt ? "路由器保持开启" : "按需开启"}
                    />
                  </div>
                  <div className="setting-desc">
                    允许同一局域网下的其他设备通过本机 IP:{settings.mixedPort} 接入代理
                  </div>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={settings.allowLan}
                  className="switch"
                  onClick={(e) => {
                    e.stopPropagation();
                    onUpdateSettings({ ...settings, allowLan: !settings.allowLan });
                  }}
                >
                  <span className="switch-thumb" />
                </button>
              </div>
            </section>
          </div>

          {!isOpenWrt && (
            <div className="settings-group">
              <div className="settings-group-head">
                <div className="settings-group-title-row">
                  <h2 className="settings-group-title">系统代理绕过名单 (Bypass)</h2>
                  <HelpTip
                    title="系统代理绕过列表"
                    summary="列在这里的域名或 IP 网段，在开启「系统代理」时会直接由操作系统直连，不经过 Mio 代理端口。"
                    scenario="访问公司内网 OA、本地开发服务或路由器后台时，可加入如 *.corp.local 或 10.0.0.0/8。"
                    recommend="保留默认内网网段，按需追加内网域名"
                  />
                </div>
                <button
                  type="button"
                  className="btn btn-secondary btn-xs"
                  onClick={() =>
                    onUpdateSettings({
                      ...settings,
                      bypassDomains: [...DEFAULT_BYPASS_DOMAINS],
                    })
                  }
                >
                  <RotateCcw size={12} />
                  <span>恢复默认</span>
                </button>
              </div>
              <section aria-label="系统代理绕过名单" className="card settings-tag-card">
                <div className="setting-desc">
                  仅在桌面端「系统代理」开启时下发至操作系统，修改后即时生效
                </div>
                <div className="setting-tag-list">
                  {settings.bypassDomains.map((item) => (
                    <span key={item} className="setting-chip mono">
                      <span>{item}</span>
                      <button
                        type="button"
                        className="setting-chip-del"
                        aria-label={`移除 ${item}`}
                        onClick={() => removeBypassItem(item)}
                      >
                        <X size={11} />
                      </button>
                    </span>
                  ))}
                </div>
                <div className="setting-tag-input-row">
                  <input
                    type="text"
                    className="input mono"
                    style={{ fontSize: 12.5, flex: 1, maxWidth: 440, minWidth: 220 }}
                    placeholder="如 *.corp.local 或 192.168.0.0/16，回车添加..."
                    value={bypassInput}
                    onChange={(e) => setBypassInput(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        addBypassItem();
                      }
                    }}
                  />
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    disabled={!bypassInput.trim()}
                    onClick={addBypassItem}
                  >
                    <Plus size={13} />
                    <span>添加</span>
                  </button>
                </div>
              </section>
            </div>
          )}
        </div>
      )}

      {/* ③ 虚拟网卡 / 路由器透明代理 (TUN) */}
      {activeTab === "tun" && (
        <div key="tun" className="settings-panel">
          <section aria-label="TUN 主开关" className="card settings-hero-card">
            <div className="settings-hero-left">
              <span
                className={`settings-hero-icon ${settings.enableTun ? "active" : ""}`}
                aria-hidden="true"
              >
                <Shield size={20} />
              </span>
              <div className="setting-info">
                <div className="setting-title">
                  <span>{isOpenWrt ? "TUN 路由器透明代理" : "TUN 虚拟网卡模式"}</span>
                  {core.tunPermission.ready && (
                    <span className="badge badge-success">
                      {isOpenWrt ? "已就绪" : "已免密授权"}
                    </span>
                  )}
                  <HelpTip
                    title={isOpenWrt ? "OpenWrt TUN 透明代理" : "TUN 虚拟网卡模式"}
                    summary={
                      isOpenWrt
                        ? "在路由器创建虚拟网卡 kaze-tun 并联动 firewall4 (fw4) 放行转发与劫持局域网 53 端口 DNS，让全家手机、电视、电脑无需任何配置自动按规则分流。"
                        : "在系统底层创建虚拟网卡接管全部 TCP/UDP 流量，让终端命令行、游戏客户端、IDE 等不遵循「系统代理」的软件也能顺利分流。"
                    }
                    scenario={
                      isOpenWrt
                        ? "需要局域网所有设备免配置自动科学上网时开启；关闭后退回手动端口代理模式。"
                        : "命令行 curl/git、Antigravity、Discord 或游戏需要走代理时开启。"
                    }
                    recommend={isOpenWrt ? "路由器推荐开启" : "按需开启"}
                  />
                </div>
                <div className="setting-desc">{core.tunPermission.message}</div>
              </div>
            </div>

            <div className="settings-hero-right">
              {!core.tunPermission.ready && !isOpenWrt && (
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  disabled={busyTun}
                  onClick={onGrantTun}
                >
                  <ShieldCheck size={14} style={{ color: "var(--primary)" }} />
                  <span>{busyTun ? "等待授权..." : "一次授权"}</span>
                </button>
              )}
              <button
                type="button"
                role="switch"
                aria-checked={settings.enableTun}
                disabled={busyTun}
                className="switch"
                onClick={() => onToggleTun(!settings.enableTun)}
              >
                <span className="switch-thumb" />
              </button>
            </div>
          </section>

          {envChecks.length > 0 && (
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              {envChecks.map((item) => {
                const showHotspotBtn =
                  item.id === "windows-ics-running" ||
                  item.id === "windows-net-status-partial";
                return (
                  <div
                    key={item.id}
                    className={item.severity === "warn" ? "alert-warning-callout" : "card"}
                    role="status"
                    style={{
                      marginTop: 0,
                      padding: "10px 14px",
                      display: "flex",
                      alignItems: "flex-start",
                      justifyContent: "space-between",
                      gap: 12,
                      flexWrap: "wrap",
                    }}
                  >
                    <div style={{ display: "flex", alignItems: "flex-start", gap: 9, minWidth: 0, flex: 1 }}>
                      <AlertCircle
                        size={15}
                        style={{
                          display: "block",
                          flexShrink: 0,
                          marginTop: 2,
                          color: item.severity === "warn" ? "var(--warning-fg)" : "var(--text-sub)",
                        }}
                      />
                      <div style={{ minWidth: 0 }}>
                        <div style={{ fontWeight: 600, fontSize: 13, marginBottom: 2 }}>{item.title}</div>
                        <div style={{ fontSize: 12, lineHeight: 1.55, overflowWrap: "anywhere" }}>
                          {item.detail}
                        </div>
                        {item.fixCommand && (
                          <code
                            className="mono"
                            style={{
                              display: "inline-block",
                              marginTop: 6,
                              fontSize: 11.5,
                              padding: "4px 8px",
                              borderRadius: 6,
                              background: "var(--surface-container)",
                              color: "var(--text)",
                              border: "1px solid var(--divider)",
                              overflowWrap: "anywhere",
                            }}
                          >
                            {item.fixCommand}
                          </code>
                        )}
                      </div>
                    </div>
                    <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
                      {showHotspotBtn && (
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          onClick={() =>
                            void api.openHotspotSettings().catch((err) => onNotifyError(String(err)))
                          }
                        >
                          打开移动热点设置
                        </button>
                      )}
                      {item.fixCommand && onCopyText && (
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          onClick={() => onCopyText(item.fixCommand!, "已复制修复命令")}
                        >
                          <Copy size={12} />
                          <span>复制命令</span>
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
          <div className="settings-group">
            <div className="settings-group-head">
              <h2 className="settings-group-title">协议栈与域名解析</h2>
              {!settings.enableTun && (
                <span className="badge badge-neutral">开启 TUN 后生效</span>
              )}
            </div>
            <section
              aria-label="协议栈与域名解析"
              className={`card setting-section ${!settings.enableTun ? "is-standby" : ""}`}
            >
              <div className="setting-row">
                <div className="setting-info">
                  <div className="setting-title">
                    <span>TUN 协议栈</span>
                    <HelpTip
                      title="TUN 协议栈 (Mixed / System / gVisor)"
                      summary="决定虚拟网卡如何拆包转发流量：Mixed（TCP 走内核、UDP 走用户态）综合最稳；System 全部走系统内核吞吐最高；gVisor 全部在用户态处理，兼容性最好但略占 CPU。"
                      scenario="日常桌面首选 Mixed；x86 软路由追求高速可选 System 或 Mixed；遇防火墙/容器网络冲突时切 gVisor。"
                      recommend="Mixed（通用）"
                    />
                  </div>
                  <div className="setting-desc">虚拟网卡底层 TCP/UDP 数据包处理模式</div>
                </div>
                <div style={{ width: 152 }}>
                  <SelectMenu
                    compact
                    ariaLabel="TUN 协议栈模式"
                    value={settings.tunStack}
                    onChange={(v) =>
                      onUpdateSettings({
                        ...settings,
                        tunStack: v as AppSettings["tunStack"],
                      })
                    }
                    options={[
                      { value: "mixed", label: "Mixed (推荐)" },
                      { value: "system", label: "System (高性能)" },
                      { value: "gvisor", label: "gVisor (高兼容)" },
                    ]}
                  />
                </div>
              </div>

              {!isOpenWrt && (
                <div
                  className="setting-row clickable-row"
                  onClick={() =>
                    onUpdateSettings({
                      ...settings,
                      tunStrictRoute: !tunStrictRoute,
                    })
                  }
                >
                  <div className="setting-info">
                    <div className="setting-title">
                      <span>严格路由 (Strict Route)</span>
                      <HelpTip
                        title="严格路由 (Strict Route)"
                        summary="强制公网流量与 DNS 解析经由 TUN 虚拟网卡，阻止物理网卡 IPv6 逃逸或系统多网卡 DNS 抢答，并已自动排除局域网/WSL2/Docker/Tailscale/AirDrop 私有网段。"
                        scenario="Windows 开启 TUN 时强烈建议保持开启；若遇特殊内网 NAS/RDP、WSL2 NAT、公司 VPN、VirtualBox 或 macOS AirDrop/局域网共享异常，关闭此项即可恢复。"
                        recommend="Windows 推荐开启；Linux / macOS 按需开启"
                      />
                    </div>
                    <div className="setting-desc">
                      防物理网卡 IPv6/DNS 逃逸（已自动排除常见内网/WSL2/AirDrop 网段；内网或 VPN 异常时关闭此项）
                    </div>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={tunStrictRoute}
                    className="switch"
                    onClick={(e) => {
                      e.stopPropagation();
                      onUpdateSettings({
                        ...settings,
                        tunStrictRoute: !tunStrictRoute,
                      });
                    }}
                  >
                    <span className="switch-thumb" />
                  </button>
                </div>
              )}

              <div className="setting-row">
                <div className="setting-info">
                  <div className="setting-title">
                    <span>DNS 增强模式</span>
                    <HelpTip
                      title="DNS 增强模式 (Fake-IP / Redir-Host)"
                      summary="Fake-IP 会秒回一个 198.18.x.x 虚拟地址并在内核里记住真实域名，零本地 DNS 等待且彻底防污染；Redir-Host 则向真实 DNS 查询并返回真实 IP。"
                      scenario="绝大多数场景用 Fake-IP 速度最快、最省心；如果个别企业 VPN、内网工具或老软件不接受 198.18.x.x 地址，可先加下方绕过名单或切换 Redir-Host。"
                      recommend="Fake-IP"
                    />
                  </div>
                  <div className="setting-desc">
                    {settings.dnsFakeIp
                      ? "Fake-IP：零解析延迟、防 DNS 污染（直连域名自动绕过）"
                      : "Redir-Host：返回真实 IP，配合海外 DoH 兜底防污染"}
                  </div>
                </div>
                <SlidingTabs
                  activeKey={settings.dnsFakeIp}
                  role="tablist"
                  aria-label="DNS 增强模式"
                  className="seg-tabs"
                >
                  <button
                    type="button"
                    role="tab"
                    aria-selected={settings.dnsFakeIp}
                    className={`seg-btn compact ${settings.dnsFakeIp ? "active-blue" : ""}`}
                    onClick={() =>
                      !settings.dnsFakeIp &&
                      onUpdateSettings({ ...settings, dnsFakeIp: true })
                    }
                  >
                    Fake-IP
                  </button>
                  <button
                    type="button"
                    role="tab"
                    aria-selected={!settings.dnsFakeIp}
                    className={`seg-btn compact ${!settings.dnsFakeIp ? "active-blue" : ""}`}
                    onClick={() =>
                      settings.dnsFakeIp &&
                      onUpdateSettings({ ...settings, dnsFakeIp: false })
                    }
                  >
                    Redir-Host
                  </button>
                </SlidingTabs>
              </div>

              <div
                className="setting-row clickable-row"
                onClick={() =>
                  onUpdateSettings({ ...settings, enableSniffer: !enableSniffer })
                }
              >
                <div className="setting-info">
                  <div className="setting-title">
                    <span>域名嗅探 (TLS / HTTP / QUIC Sniffer)</span>
                    <HelpTip
                      title="域名嗅探 (Sniffer)"
                      summary="当软件绕过系统 DNS 直接用 IP 发起连接时，从 TLS 握手 (SNI)、HTTP Host 或 QUIC 数据包中还原真实访问域名，确保规则精准命中。"
                      scenario="TUN 或 OpenWrt 透明代理下强烈建议开启，防止 AI、流媒体或浏览器 DoH 连接漏过域名规则。"
                      recommend="保持开启"
                    />
                  </div>
                  <div className="setting-desc">
                    从纯 IP 流量中识别目标域名，保障分流与规则匹配准确率
                  </div>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={enableSniffer}
                  className="switch"
                  onClick={(e) => {
                    e.stopPropagation();
                    onUpdateSettings({ ...settings, enableSniffer: !enableSniffer });
                  }}
                >
                  <span className="switch-thumb" />
                </button>
              </div>
            </section>
          </div>

          {settings.dnsFakeIp && (
            <div className="settings-group">
              <div className="settings-group-head">
                <div className="settings-group-title-row">
                  <h2 className="settings-group-title">Fake-IP 额外绕过域名</h2>
                  <HelpTip
                    title="Fake-IP 额外绕过域名"
                    summary="匹配这里的域名在 Fake-IP 模式下也会返回真实 IP（内置已自动排除 *.lan、NTP、STUN 及你手动设置的直连规则）。"
                    scenario="某些游戏联机、企业 VPN 或 NAS 域名需要拿到真实 IP 时填入（如 +.corp.internal）。"
                    recommend="按需添加"
                  />
                </div>
                <span className="settings-group-hint mono">
                  已添加 {fakeIpExtras.length} 项
                </span>
              </div>
              <section
                aria-label="Fake-IP 额外绕过域名"
                className={`card settings-tag-card ${!settings.enableTun ? "is-standby" : ""}`}
              >
                <div className="setting-desc">
                  这些域名将直接返回真实 IP，避免企业 VPN、游戏联机或内网服务不兼容 Fake-IP
                </div>
                {fakeIpExtras.length > 0 && (
                  <div className="setting-tag-list">
                    {fakeIpExtras.map((item) => (
                      <span key={item} className="setting-chip mono">
                        <span>{item}</span>
                        <button
                          type="button"
                          className="setting-chip-del"
                          aria-label={`移除 ${item}`}
                          onClick={() => removeFakeIpExtra(item)}
                        >
                          <X size={11} />
                        </button>
                      </span>
                    ))}
                  </div>
                )}
                <div className="setting-tag-input-row">
                  <input
                    type="text"
                    className="input mono"
                    style={{ fontSize: 12.5, flex: 1, maxWidth: 440, minWidth: 220 }}
                    placeholder="如 +.corp.internal 或 *.epicgames.com，回车添加..."
                    value={fakeIpInput}
                    onChange={(e) => setFakeIpInput(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        addFakeIpExtra();
                      }
                    }}
                  />
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    disabled={!fakeIpInput.trim()}
                    onClick={addFakeIpExtra}
                  >
                    <Plus size={13} />
                    <span>添加</span>
                  </button>
                </div>
              </section>
            </div>
          )}
        </div>
      )}

      {/* ④ 高级与调试 */}
      {activeTab === "advanced" && (
        <div key="advanced" className="settings-panel">
          <div className="settings-group">
            <div className="settings-group-head">
              <h2 className="settings-group-title">网络与测速性能</h2>
            </div>
            <section aria-label="网络与测速性能" className="card setting-section">
              <div
                className="setting-row clickable-row"
                onClick={() => onUpdateSettings({ ...settings, ipv6: !settings.ipv6 })}
              >
                <div className="setting-info">
                  <div className="setting-title">
                    <span>IPv6 流量支持</span>
                    <HelpTip
                      title="IPv6 流量支持"
                      summary="启用 Mihomo 内核 IPv6 协议栈与 DNS AAAA 解析。开启后支持经代理转发 IPv6 流量。"
                      scenario="确认宽带和机场节点均原生支持 IPv6 时再开启；若节点不支持 IPv6，开启反而容易导致网页等待超时。"
                      recommend="默认关闭（有 IPv6 节点再开）"
                    />
                  </div>
                  <div className="setting-desc">开启内核 IPv6 转发与 DNS AAAA 记录解析</div>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={settings.ipv6}
                  className="switch"
                  onClick={(e) => {
                    e.stopPropagation();
                    onUpdateSettings({ ...settings, ipv6: !settings.ipv6 });
                  }}
                >
                  <span className="switch-thumb" />
                </button>
              </div>

              <div
                className="setting-row clickable-row"
                onClick={() =>
                  onUpdateSettings({ ...settings, tcpConcurrent: !tcpConcurrent })
                }
              >
                <div className="setting-info">
                  <div className="setting-title">
                    <span>TCP 并发连接 (TCP Concurrent)</span>
                    <HelpTip
                      title="TCP 并发连接"
                      summary="当目标域名解析出多个 IP 时，同时向多个 IP 发起 TCP 握手并取最快连通的那个，明显加快网页和节点建连速度。"
                      scenario="桌面端与 x86 软路由推荐开启；极低内存嵌入式路由器或并发连接数受限的网络可关闭。"
                      recommend="保持开启"
                    />
                  </div>
                  <div className="setting-desc">并发竞速多 IP 解析结果，降低连接建立延迟</div>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={tcpConcurrent}
                  className="switch"
                  onClick={(e) => {
                    e.stopPropagation();
                    onUpdateSettings({ ...settings, tcpConcurrent: !tcpConcurrent });
                  }}
                >
                  <span className="switch-thumb" />
                </button>
              </div>

              <div
                className="setting-row clickable-row"
                onClick={() =>
                  onUpdateSettings({ ...settings, unifiedDelay: !unifiedDelay })
                }
              >
                <div className="setting-info">
                  <div className="setting-title">
                    <span>统一延迟测速 (Unified Delay)</span>
                    <HelpTip
                      title="统一延迟测速"
                      summary="剔除首次 TCP/TLS 握手带来的额外耗时，按两次往返计算真实传输延迟，让不同协议（SS / Trojan / VLESS / Hysteria2）的测速结果更公平可比。"
                      scenario="用于代理页与节点健康页测速和 Auto 自动选路。"
                      recommend="保持开启"
                    />
                  </div>
                  <div className="setting-desc">剔除首次握手抖动，使不同协议延迟对比更真实</div>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={unifiedDelay}
                  className="switch"
                  onClick={(e) => {
                    e.stopPropagation();
                    onUpdateSettings({ ...settings, unifiedDelay: !unifiedDelay });
                  }}
                >
                  <span className="switch-thumb" />
                </button>
              </div>

              <div className="setting-row">
                <div className="setting-info">
                  <div className="setting-title">
                    <label htmlFor="url-test-interval">URL-Test 自动测速间隔</label>
                    <HelpTip
                      title="URL-Test 自动测速间隔"
                      summary="控制自动测速策略组与节点池后台健康检查的周期（单位：秒）。间隔越长后台探测越省电省流量，间隔越短故障切换越灵敏。"
                      recommend="默认 3600 秒（1 小时）；可按需在 30 ~ 86400 秒间调整"
                    />
                  </div>
                  <div className="setting-desc">
                    用于自动优选与节点池健康检查。默认 3600 秒，单独指定间隔的自建分组除外。
                  </div>
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <input
                    id="url-test-interval"
                    className="input mono"
                    type="number"
                    style={{ width: 116, textAlign: "right" }}
                    min={30}
                    max={86400}
                    value={intervalDraft}
                    onChange={(e) => setIntervalDraft(e.target.value)}
                    onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); }}
                    onBlur={() => {
                      const value = Number(intervalDraft);
                      if (!Number.isInteger(value) || value < 30 || value > 86400) {
                        setIntervalDraft(String(interval));
                        onNotifyError("测速间隔请输入 30 至 86400 之间的整数秒");
                      } else {
                        setIntervalDraft(String(value));
                        if (value !== interval) {
                          onUpdateSettings({ ...settings, urlTestInterval: value });
                        }
                      }
                    }}
                  />
                  <span className="setting-desc">秒</span>
                </div>
              </div>
              <div
                className="setting-row clickable-row"
                onClick={() =>
                  void onUpdateSettings({
                    ...settings,
                    avoidHighRateInAuto: !(settings.avoidHighRateInAuto ?? true),
                  })
                }
              >
                <div className="setting-info">
                  <div className="setting-title">
                    <span>自动测速避让高倍率节点</span>
                    <HelpTip
                      title="自动测速避让高倍率节点"
                      summary="开启后，Auto 自动测速、各场景自动优选与容灾池会自动排除节点名中包含 1.5x / 2x / 3x / 10x / 倍 / 高倍 的线路，避免大流量兜底误烧高倍流量或触发专线限速断流。"
                      scenario="手选列表仍完整保留所有高倍节点，随时可以手动切换；若订阅里全部为高倍节点，会自动回退不过滤。"
                      recommend="推荐开启"
                    />
                  </div>
                  <div className="setting-desc">
                    仅影响自动测速 / 自动优选 / 容灾池，手动选择列表仍保留全部节点
                  </div>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-label="自动测速避让高倍率节点"
                  aria-checked={settings.avoidHighRateInAuto ?? true}
                  className="switch"
                  onClick={(e) => {
                    e.stopPropagation();
                    void onUpdateSettings({
                      ...settings,
                      avoidHighRateInAuto: !(settings.avoidHighRateInAuto ?? true),
                    });
                  }}
                >
                  <span className="switch-thumb" />
                </button>
              </div>
              <div
                className="setting-row clickable-row"
                onClick={() =>
                  void onUpdateSettings({
                    ...settings,
                    resolveCnIpForDirect: !(settings.resolveCnIpForDirect ?? true),
                  })
                }
              >
                <div className="setting-info">
                  <div className="setting-title">
                    <span>使用国内 DNS 解析判定大陆 IP</span>
                    <HelpTip
                      title="使用国内 DNS 解析判定大陆 IP"
                      summary="开启后，geoip-cn 与末尾 GEOIP,CN 将移除 no-resolve，未收录进 geosite-cn 的国内域名（如 rumt-zh.com、小众国内 CDN）会经阿里/腾讯加密 DoH 解析出大陆 IP 并直接走 DIRECT，避免误入 Final 兜底。"
                      scenario="日常优先省流量与国内直连速度时保持开启；若追求严格零境内 DNS 泄露（让泄露检测保持全绿），可关闭此开关。"
                      recommend="默认开启"
                    />
                  </div>
                  <div className="setting-desc">
                    默认开启以兜底绝大多数国内直连流量；关闭后恢复 no-resolve 严格防 DNS 泄露
                  </div>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-label="使用国内 DNS 解析判定大陆 IP"
                  aria-checked={settings.resolveCnIpForDirect ?? true}
                  className="switch"
                  onClick={(e) => {
                    e.stopPropagation();
                    void onUpdateSettings({
                      ...settings,
                      resolveCnIpForDirect: !(settings.resolveCnIpForDirect ?? true),
                    });
                  }}
                >
                  <span className="switch-thumb" />
                </button>
              </div>
              <div className="setting-row vertical">
                <div className="setting-info">
                  <div className="setting-title">
                    <span>自定义节点排除关键词</span>
                    <HelpTip
                      title="自定义节点排除关键词"
                      summary="按字面子串（不区分大小写，非正则）过滤订阅里的无用节点，支持一次输入多个词并用逗号或分号分隔。"
                      scenario="适用于机场带有非标准提示节点（如「返利」「测速专用」「维护中」）需要自动隐藏的场景。"
                    />
                  </div>
                  <div className="setting-desc">
                    大小写不敏感子串匹配，命中的节点将被自动隐藏（可在「代理」页底部查看已过滤列表）
                  </div>
                </div>
                <div className="setting-tag-input-row">
                  <input
                    type="text"
                    className="input mono"
                    style={{ width: 280 }}
                    aria-label="自定义节点排除关键词"
                    placeholder="输入关键词回车添加（逗号分隔），如：到期、测试"
                    value={extraExcludeInput}
                    onChange={(e) => setExtraExcludeInput(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && !e.nativeEvent.isComposing && e.keyCode !== 229) {
                        e.preventDefault();
                        void addExtraExclude();
                      }
                    }}
                  />
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    disabled={!extraExcludeInput.trim()}
                    onClick={() => void addExtraExclude()}
                  >
                    <Plus size={13} />
                    <span>添加</span>
                  </button>
                </div>
                {extraExcludes.length > 0 && (
                  <div className="setting-tag-list">
                    {extraExcludes.map((item) => (
                      <span key={item} className="setting-chip mono">
                        <span>{item}</span>
                        <button
                          type="button"
                          className="setting-chip-del"
                          aria-label={`移除排除关键词 ${item}`}
                          onClick={() => removeExtraExclude(item)}
                        >
                          <X size={11} />
                        </button>
                      </span>
                    ))}
                  </div>
                )}
              </div>
              <div className="setting-row vertical">
                <div className="setting-info">
                  <div className="setting-title">
                    <span>强制保留节点关键词</span>
                    <HelpTip
                      title="强制保留节点关键词"
                      summary="最高优先级的白名单子串匹配（不区分大小写），命中后会覆盖内置信息节点过滤与自定义排除规则。"
                      scenario="当某条真实节点名称恰好包含「官网」「客服」等字样被误杀时，可在此添加或直接在代理页「已自动过滤节点」点击一键保留。"
                    />
                  </div>
                  <div className="setting-desc">
                    优先级高于内置信息节点过滤与自定义排除，用于救回被误杀的真实节点
                  </div>
                </div>
                <div className="setting-tag-input-row">
                  <input
                    type="text"
                    className="input mono"
                    style={{ width: 280 }}
                    aria-label="强制保留节点关键词"
                    placeholder="输入关键词或节点名回车添加（逗号分隔）"
                    value={keepNodeInput}
                    onChange={(e) => setKeepNodeInput(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" && !e.nativeEvent.isComposing && e.keyCode !== 229) {
                        e.preventDefault();
                        void addKeepKeyword();
                      }
                    }}
                  />
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    disabled={!keepNodeInput.trim()}
                    onClick={() => void addKeepKeyword()}
                  >
                    <Plus size={13} />
                    <span>添加</span>
                  </button>
                </div>
                {keepKeywords.length > 0 && (
                  <div className="setting-tag-list">
                    {keepKeywords.map((item) => (
                      <span key={item} className="setting-chip mono">
                        <span>{item}</span>
                        <button
                          type="button"
                          className="setting-chip-del"
                          aria-label={`移除保留关键词 ${item}`}
                          onClick={() => removeKeepKeyword(item)}
                        >
                          <X size={11} />
                        </button>
                      </span>
                    ))}
                  </div>
                )}
              </div>
              <div className="setting-row vertical">
                <div className="setting-info">
                  <div className="setting-title">
                    <span>延迟测速 URL</span>
                    <HelpTip
                      title="延迟测速 URL"
                      summary="执行节点测速和自动选路时请求的轻量级测试地址（通常返回 HTTP 204 空响应，消耗流量极低）。"
                      scenario="若默认 Google 204 在某些节点表现异常或你想侧重检测 Cloudflare / GitHub 连通性，可直接点选下方预设或自定义 URL。"
                      recommend="Google 204 或 Cloudflare 204"
                    />
                  </div>
                  <div className="setting-desc">用于节点测速、健康度雷达检测与自动优选</div>
                </div>
                <div className="setting-preset-row">
                  {TEST_URL_PRESETS.map((p) => (
                    <button
                      key={p.url}
                      type="button"
                      className={`health-region-pill ${settings.testUrl === p.url ? "active" : ""}`}
                      onClick={() => {
                        setTestUrlDraft(p.url);
                        if (p.url !== settings.testUrl) {
                          onUpdateSettings({ ...settings, testUrl: p.url });
                        }
                      }}
                    >
                      {p.label}
                    </button>
                  ))}
                </div>
                <input
                  type="url"
                  aria-label="延迟测速 URL"
                  className="input mono"
                  style={{ fontSize: 12.5, maxWidth: 560 }}
                  value={testUrlDraft}
                  onChange={(e) => setTestUrlDraft(e.target.value)}
                  onBlur={commitTestUrl}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") e.currentTarget.blur();
                  }}
                />
              </div>
            </section>
          </div>

          <div className="settings-group">
            <div className="settings-group-head">
              <h2 className="settings-group-title">YAML 全局覆写</h2>
            </div>
            <section aria-label="YAML 全局覆写" className="card setting-section">
              <div className="setting-row">
                <div className="setting-info">
                  <div className="setting-title">
                    <span>YAML 全局覆写</span>
                    <span
                      className={`badge ${
                        effectiveOverride.enabled && overrideLineCount > 0
                          ? "badge-success"
                          : overrideLineCount > 0
                            ? "badge-primary"
                            : "badge-neutral"
                      }`}
                    >
                      {effectiveOverride.enabled && overrideLineCount > 0
                        ? `已启用 · ${overrideLineCount} 行`
                        : overrideLineCount > 0
                          ? `已编写 · ${overrideLineCount} 行`
                          : "未配置"}
                    </span>
                    <HelpTip
                      title="YAML 全局覆写"
                      summary="在 Mio 每次生成 Mihomo 配置的最后阶段自动深度合并自定义 YAML，支持 dns / tun / sniffer / hosts 深度合并以及 prepend-rules / append-rules / append-fake-ip-filter 等专用操作符。"
                      scenario="需要自定义 DoH DNS、静态 Hosts、屏蔽 QUIC UDP 443 或追加高级 Mihomo 字段，又不想每次重载被覆盖时使用。"
                      recommend="保存前自动运行 mihomo -t 真内核校验；异常时可一键关闭总开关绕过而不丢内容"
                    />
                  </div>
                  <div className="setting-desc">
                    支持多合一与单订阅双模式，自动保护 external-controller / secret 与内部探针
                  </div>
                </div>
                <div className="setting-inline-actions">
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    onClick={() => setOverrideModalOpen(true)}
                  >
                    <FileCode2 size={13} />
                    <span>编辑覆写 YAML</span>
                  </button>
                  <button
                    type="button"
                    role="switch"
                    disabled={togglingOverride}
                    aria-checked={effectiveOverride.enabled}
                    aria-label="启用 YAML 全局覆写"
                    className="switch"
                    onClick={() => void handleToggleOverrideQuick()}
                  >
                    <span className="switch-thumb" />
                  </button>
                </div>
              </div>
            </section>
          </div>

          <div className="settings-group">
            <div className="settings-group-head">
              <h2 className="settings-group-title">本地 MCP 服务与 AI 接入</h2>
            </div>
            <section aria-label="本地 MCP 服务与 AI 接入" className="card setting-section">
              {!isOpenWrt ? (
                <>
                  <div
                    className="setting-row clickable-row"
                    onClick={() =>
                      onUpdateSettings({
                        ...settings,
                        localApiEnabled: !localApiEnabled,
                      })
                    }
                  >
                    <div className="setting-info">
                      <div className="setting-title">
                        <span>桌面端本地 MCP 服务</span>
                        <span
                          className={`badge ${
                            localApiEnabled
                              ? localApiStatus && !localApiStatus.running
                                ? "badge-error"
                                : "badge-success"
                              : "badge-neutral"
                          }`}
                        >
                          {localApiEnabled
                            ? localApiStatus && !localApiStatus.running
                              ? "启动失败"
                              : `运行中 · ${localApiStatus?.bindAddr ?? `127.0.0.1:${settings.localApiPort ?? 19198}`}`
                            : "已关闭"}
                        </span>
                        <HelpTip
                          title="Mio 原生 MCP Server（POST /mcp）"
                          summary="开启后 Mio 会在本机启动受 Bearer Token 保护的纯 MCP Server（Streamable HTTP），完整覆盖策略分组、规则、订阅、自建/链式节点、测速、路由诊断、解锁探测、系统代理/TUN 与 YAML 覆写等全部手动操作。"
                          scenario="想让 Claude Code / Codex / Cursor / Antigravity 等本地 AI 直接帮你建专线分组、查分流、排障或管理设置时开启；不需要时保持关闭零暴露。"
                          recommend="默认关闭；开启后仅监听 127.0.0.1 并开启 CSRF / Origin / DNS Rebinding 防护"
                        />
                      </div>
                      <div className="setting-desc">
                        仅暴露原生 MCP Server（POST /mcp），覆盖全部手动操作，供 AI 工具零胶水直连
                      </div>
                    </div>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={localApiEnabled}
                      aria-label="开启桌面端本地 MCP 服务"
                      className="switch"
                      onClick={(e) => {
                        e.stopPropagation();
                        onUpdateSettings({
                          ...settings,
                          localApiEnabled: !localApiEnabled,
                        });
                      }}
                    >
                      <span className="switch-thumb" />
                    </button>
                  </div>

                  {localApiEnabled && (
                    <div className="setting-children">
                      {localApiStatus && !localApiStatus.running && localApiStatus.lastError && (
                        <div className="form-error-banner" style={{ margin: "4px 0 8px" }}>
                          {localApiStatus.lastError}
                        </div>
                      )}
                      <div className="setting-row">
                        <div className="setting-info">
                          <div className="setting-title">
                            <span>MCP 监听端口</span>
                          </div>
                          <div className="setting-desc mono" style={{ fontSize: 12 }}>
                            POST http://{localApiAllowLan ? "0.0.0.0" : "127.0.0.1"}:
                            {settings.localApiPort ?? 19198}/mcp
                          </div>
                        </div>
                        <div className="setting-inline-actions">
                          {onCopyText && (
                            <button
                              type="button"
                              className="btn btn-ghost btn-sm"
                              onClick={() =>
                                onCopyText(
                                  `http://127.0.0.1:${settings.localApiPort ?? 19198}/mcp`,
                                  "已复制 Mio 本地 MCP 端点地址"
                                )
                              }
                            >
                              <Copy size={13} />
                              <span>复制地址</span>
                            </button>
                          )}
                          <input
                            type="number"
                            aria-label="本地 MCP 监听端口"
                            min={1024}
                            max={65535}
                            className="input mono"
                            style={{ width: 108, textAlign: "right" }}
                            value={localApiPort}
                            onChange={(e) => setLocalApiPort(e.target.value)}
                            onBlur={commitLocalApiPort}
                            onKeyDown={(e) => {
                              if (e.key === "Enter") e.currentTarget.blur();
                            }}
                          />
                        </div>
                      </div>

                      <div className="setting-row">
                        <div className="setting-info">
                          <div className="setting-title">
                            <span>Bearer 访问令牌 (Token)</span>
                          </div>
                          <div className="setting-desc mono" style={{ fontSize: 12 }}>
                            {showApiToken
                              ? localApiToken || "未生成"
                              : localApiToken
                                ? `${localApiToken.slice(0, 8)}••••••••••••`
                                : "未生成"}
                          </div>
                        </div>
                        <div className="setting-inline-actions">
                          <button
                            type="button"
                            className="btn btn-ghost btn-sm"
                            title={showApiToken ? "隐藏令牌" : "显示令牌"}
                            onClick={() => setShowApiToken((v) => !v)}
                          >
                            {showApiToken ? <EyeOff size={13} /> : <Eye size={13} />}
                          </button>
                          {onCopyText && localApiToken && (
                            <button
                              type="button"
                              className="btn btn-secondary btn-sm"
                              onClick={() => onCopyText(localApiToken, "已复制本地 MCP Token")}
                            >
                              <Copy size={13} />
                              <span>复制</span>
                            </button>
                          )}
                          <button
                            type="button"
                            className="btn btn-secondary btn-sm"
                            disabled={rotatingToken}
                            onClick={() => void handleRotateApiToken()}
                          >
                            {rotatingToken ? (
                              <Loader2 size={13} className="is-spinning" />
                            ) : (
                              <KeyRound size={13} />
                            )}
                            <span>重置</span>
                          </button>
                        </div>
                      </div>

                      <div
                        className="setting-row clickable-row"
                        onClick={() =>
                          onUpdateSettings({
                            ...settings,
                            localApiAllowLan: !localApiAllowLan,
                          })
                        }
                      >
                        <div className="setting-info">
                          <div className="setting-title">
                            <span>允许局域网设备连接 MCP</span>
                            <HelpTip
                              title="允许局域网连接 MCP"
                              summary="默认仅监听 127.0.0.1（仅本机可访问）。开启后绑定 0.0.0.0，同局域网的其他机器可通过 Bearer Token 连接本机 MCP 服务。"
                              scenario="仅在可信家庭局域网中需要跨设备 AI 联动时开启；公共 Wi-Fi 下务必关闭。"
                              recommend="保持关闭（默认仅本机回环）"
                            />
                          </div>
                          <div className="setting-desc">
                            关闭时强校验本机回环 Host，防御 DNS Rebinding 攻击
                          </div>
                        </div>
                        <button
                          type="button"
                          role="switch"
                          aria-checked={localApiAllowLan}
                          aria-label="允许局域网设备连接 MCP"
                          className="switch"
                          onClick={(e) => {
                            e.stopPropagation();
                            onUpdateSettings({
                              ...settings,
                              localApiAllowLan: !localApiAllowLan,
                            });
                          }}
                        >
                          <span className="switch-thumb" />
                        </button>
                      </div>

                      <div className="setting-row vertical ai-connect-row">
                        <div className="setting-info">
                          <div className="setting-title">
                            <Bot size={14} />
                            <span>一键接入 AI 工具</span>
                            <span className="badge badge-primary">全量 MCP 工具 + 教程</span>
                          </div>
                          <div className="setting-desc">
                            支持一键复制原生 MCP 配置 JSON（Streamable HTTP，含本机 Bearer Token）或 AI 协作提示词（仅粘贴给可信本地 AI 工具）
                          </div>
                        </div>
                        <div className="setting-dev-actions">
                          {onCopyText && (
                            <button
                              type="button"
                              className="btn btn-primary btn-sm"
                              disabled={Boolean(localApiStatus && !localApiStatus.running)}
                              title={
                                localApiStatus && !localApiStatus.running
                                  ? "本地 MCP 服务暂未启动，请先解决端口冲突"
                                  : "复制含本机 Bearer Token 的 MCP 配置 JSON"
                              }
                              onClick={() =>
                                onCopyText(
                                  buildMcpConfigJson(),
                                  "已复制 MCP 配置 JSON（含本机 Bearer Token，可粘贴到 Claude Code / Cursor / Antigravity）"
                                )
                              }
                            >
                              <Copy size={13} />
                              <span>复制 MCP 配置 (JSON)</span>
                            </button>
                          )}
                          {onCopyText && (
                            <button
                              type="button"
                              className="btn btn-secondary btn-sm"
                              onClick={() =>
                                onCopyText(
                                  buildAiAccessPrompt(),
                                  "已复制 MCP AI 接入提示词（含端点、凭证与工具规范）"
                                )
                              }
                            >
                              <Sparkles size={13} />
                              <span>复制 AI 接入提示词</span>
                            </button>
                          )}
                          <button
                            type="button"
                            className="btn btn-secondary btn-sm"
                            onClick={() => void openAiGuideModal()}
                          >
                            <BookOpen size={13} />
                            <span>查看实时 MCP 手册 (MD)</span>
                          </button>
                        </div>
                      </div>
                    </div>
                  )}
                </>
              ) : (
                <div className="setting-row vertical ai-connect-row">
                  <div className="setting-info">
                    <div className="setting-title">
                      <Bot size={14} />
                      <span>OpenWrt 原生 MCP 服务与 AI 接入</span>
                      <span className="badge badge-success">已就绪</span>
                    </div>
                    <div className="setting-desc mono" style={{ fontSize: 12 }}>
                      POST {typeof window !== "undefined" ? `${window.location.origin}/mcp` : "/mcp"}
                    </div>
                  </div>
                  <div className="setting-dev-actions">
                    {onCopyText && (
                      <button
                        type="button"
                        className="btn btn-primary btn-sm"
                        onClick={() =>
                          onCopyText(
                            buildMcpConfigJson(),
                            getRuntimeInfo()?.authRequired
                              ? "已复制 OpenWrt MCP 配置 JSON（请先登录后将 Token 填入 YOUR_OPENWRT_LOGIN_TOKEN）"
                              : "已复制 OpenWrt MCP 配置 JSON（无需密码，可直接粘贴到 Claude Code / Cursor / Antigravity）"
                          )
                        }
                      >
                        <Copy size={13} />
                        <span>复制 MCP 配置 (JSON)</span>
                      </button>
                    )}
                    {onCopyText && (
                      <button
                        type="button"
                        className="btn btn-secondary btn-sm"
                        onClick={() =>
                          onCopyText(
                            buildAiAccessPrompt(),
                            "已复制 OpenWrt MCP 接入提示词"
                          )
                        }
                      >
                        <Sparkles size={13} />
                        <span>复制 AI 接入提示词</span>
                      </button>
                    )}
                    <button
                      type="button"
                      className="btn btn-secondary btn-sm"
                      onClick={() => void openAiGuideModal()}
                    >
                      <BookOpen size={13} />
                      <span>查看实时 MCP 手册 (MD)</span>
                    </button>
                  </div>
                </div>
              )}
            </section>
          </div>

          <div className="settings-group">
            <div className="settings-group-head">
              <h2 className="settings-group-title">日志与 Mihomo 外部控制接口</h2>
            </div>
            <section aria-label="日志与 Mihomo 外部控制接口" className="card setting-section">
              <div className="setting-row">
                <div className="setting-info">
                  <div className="setting-title">
                    <span>日志记录级别</span>
                    <HelpTip
                      title="日志记录级别"
                      summary="控制 Mihomo 内核输出多少运行细节：Info 记录常规分流与连接事件；Warning/Error 仅记录异常；Debug 输出最全的规则/DNS 调试信息。"
                      scenario="排查某个网站为什么没走代理时临时开 Debug，平时保持 Info 或 Warning 最省性能。"
                      recommend="Info（排查问题时开 Debug）"
                    />
                  </div>
                  <div className="setting-desc">控制内核运行日志的详细程度</div>
                </div>
                <div style={{ width: 140 }}>
                  <SelectMenu
                    compact
                    ariaLabel="日志记录级别"
                    value={settings.logLevel}
                    onChange={(v) =>
                      onUpdateSettings({
                        ...settings,
                        logLevel: v as AppSettings["logLevel"],
                      })
                    }
                    options={[
                      { value: "info", label: "Info" },
                      { value: "warning", label: "Warning" },
                      { value: "error", label: "Error" },
                      { value: "debug", label: "Debug" },
                    ]}
                  />
                </div>
              </div>

              <div className="setting-row">
                <div className="setting-info">
                  <div className="setting-title">
                    <span>Mihomo 外部控制端口 (External Controller)</span>
                    <HelpTip
                      title="Mihomo 外部控制接口 (External Controller)"
                      summary="Mihomo 内核原生暴露在 127.0.0.1 的 REST/WebSocket 接口，适合第三方面板（MetaCubeXD / Yacd）或 AI 只读观测实时流量、DNS 解析、内核规则与日志流。"
                      scenario="注意：直接改此端口只影响内核内存态，Mio 下次重载会覆盖；需要持久修改配置请使用上方的 Mio 原生 MCP 服务。"
                      recommend="默认 19097（仅监听本机回环）"
                    />
                  </div>
                  <div className="setting-desc mono" style={{ fontSize: 12 }}>
                    http://127.0.0.1:{settings.controllerPort} · Secret{" "}
                    {showCoreSecret
                      ? settings.controllerSecret
                      : settings.controllerSecret
                        ? `${settings.controllerSecret.slice(0, 6)}••••••`
                        : "未设置"}{" "}
                    · 数据目录 {core.dataDir}
                  </div>
                </div>
                <div className="setting-inline-actions">
                  <button
                    type="button"
                    className="btn btn-ghost btn-sm"
                    title={showCoreSecret ? "隐藏密钥" : "显示密钥"}
                    onClick={() => setShowCoreSecret((v) => !v)}
                  >
                    {showCoreSecret ? <EyeOff size={13} /> : <Eye size={13} />}
                  </button>
                  <input
                    type="number"
                    aria-label="外部控制端口"
                    min={1024}
                    max={65535}
                    className="input mono"
                    style={{ width: 108, textAlign: "right" }}
                    value={controllerPort}
                    onChange={(e) => setControllerPort(e.target.value)}
                    onBlur={commitControllerPort}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") e.currentTarget.blur();
                    }}
                  />
                </div>
              </div>

              <div className="setting-row vertical">
                <div className="setting-info">
                  <div className="setting-title">开发者快捷工具</div>
                  <div className="setting-desc">查看内核日志、生效配置或复制本地控制凭证</div>
                </div>
                <div className="setting-dev-actions">
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    onClick={onOpenLogs}
                  >
                    <Terminal size={13} />
                    <span>运行日志</span>
                  </button>
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    onClick={onInspectGeneratedYaml}
                  >
                    <Code2 size={13} />
                    <span>查看生效配置</span>
                  </button>
                  {!isOpenWrt && (
                    <button
                      type="button"
                      className="btn btn-secondary btn-sm"
                      onClick={onOpenConfigDir}
                    >
                      <FolderOpen size={13} />
                      <span>打开配置目录</span>
                    </button>
                  )}
                  {onCopyText && (
                    <>
                      <button
                        type="button"
                        className="btn btn-secondary btn-sm"
                        onClick={() =>
                          onCopyText(
                            `http://127.0.0.1:${settings.controllerPort}`,
                            "已复制控制接口地址"
                          )
                        }
                      >
                        <Copy size={13} />
                        <span>复制接口</span>
                      </button>
                      <button
                        type="button"
                        className="btn btn-secondary btn-sm"
                        onClick={() =>
                          onCopyText(settings.controllerSecret, "已复制控制接口密钥")
                        }
                      >
                        <Copy size={13} />
                        <span>复制密钥</span>
                      </button>
                    </>
                  )}
                </div>
              </div>
            </section>
          </div>
        </div>
      )}

      {/* ⑤ 更新与维护 */}
      {activeTab === "updates" && (
        <div key="updates" className="settings-panel">
          <div className="settings-group">
            <div className="settings-group-head">
              <h2 className="settings-group-title">版本状态</h2>
            </div>
            <div className="settings-version-grid">
              {/* Mio Client / Server Card */}
              <section aria-label="Mio 版本" className="card settings-version-card">
                <div className="settings-version-head">
                  <span className="settings-version-label">
                    {isOpenWrt ? "Mio · OpenWrt 服务端" : "Mio 客户端"}
                  </span>
                  {appUpdate?.hasUpdate ? (
                    <span className="badge badge-primary mono">
                      新版本 v{appUpdate.latestVersion.replace(/^v/i, "")}
                    </span>
                  ) : appUpdate ? (
                    <span className="badge badge-success">已是最新</span>
                  ) : null}
                </div>

                <div className="settings-version-num mono">
                  {core.appVersion ? `v${core.appVersion.replace(/^v/i, "")}` : "—"}
                </div>

                <div className="settings-version-foot">
                  <span className="settings-version-sub mono">zhiyang66/mio</span>
                  {appUpdate?.hasUpdate ? (
                    <button
                      type="button"
                      className="btn btn-primary btn-sm"
                      onClick={onOpenUpdateModal}
                    >
                      <Download size={13} />
                      <span>查看更新</span>
                    </button>
                  ) : (
                    <button
                      type="button"
                      className="btn btn-secondary btn-sm"
                      disabled={checkingAppUpdate}
                      onClick={onCheckAppUpdate}
                    >
                      {checkingAppUpdate ? (
                        <Loader2 size={13} className="is-spinning" />
                      ) : (
                        <RefreshCw size={13} />
                      )}
                      <span>{checkingAppUpdate ? "检查中..." : "检查更新"}</span>
                    </button>
                  )}
                </div>
              </section>

              {/* Mihomo Core Card */}
              <section aria-label="Mihomo 内核版本" className="card settings-version-card">
                <div className="settings-version-head">
                  <span className="settings-version-label">Mihomo Meta 内核</span>
                  {!core.binaryPath ? (
                    <span className="badge badge-warning">未安装</span>
                  ) : coreUpdate?.hasUpdate ? (
                    <span className="badge badge-primary mono">
                      可升级 {coreUpdate.latestVersion}
                    </span>
                  ) : coreUpdate ? (
                    <span className="badge badge-success">已是最新</span>
                  ) : null}
                </div>

                <div className="settings-version-num mono">
                  {core.binaryPath ? formatCoreVersion(core.version) : "未安装"}
                </div>

                <div className="settings-version-foot">
                  <span className="settings-version-sub">
                    {core.binaryPath ? "启动自动托管运行" : "需下载适配当前架构内核"}
                  </span>
                  {!core.binaryPath || coreUpdate?.hasUpdate ? (
                    <button
                      type="button"
                      className="btn btn-primary btn-sm"
                      disabled={upgradingCore}
                      onClick={onUpgradeCore}
                    >
                      {upgradingCore ? (
                        <Loader2 size={13} className="is-spinning" />
                      ) : (
                        <Download size={13} />
                      )}
                      <span>
                        {upgradingCore
                          ? "处理中..."
                          : !core.binaryPath
                            ? "一键下载"
                            : "一键升级"}
                      </span>
                    </button>
                  ) : (
                    <button
                      type="button"
                      className="btn btn-secondary btn-sm"
                      disabled={checkingCoreUpdate || upgradingCore}
                      onClick={onCheckCoreUpdate}
                    >
                      {checkingCoreUpdate ? (
                        <Loader2 size={13} className="is-spinning" />
                      ) : (
                        <RefreshCw size={13} />
                      )}
                      <span>{checkingCoreUpdate ? "检查中..." : "检查更新"}</span>
                    </button>
                  )}
                </div>
              </section>
            </div>
          </div>

          <div className="settings-group">
            <div className="settings-group-head">
              <h2 className="settings-group-title">后台自动检测</h2>
            </div>
            <section aria-label="后台自动检测" className="card setting-section">
              <div
                className="setting-row clickable-row"
                onClick={() =>
                  onUpdateSettings({
                    ...settings,
                    autoCheckUpdate: !(settings.autoCheckUpdate ?? true),
                  })
                }
              >
                <div className="setting-info">
                  <div className="setting-title">
                    <span>自动检测更新</span>
                    <HelpTip
                      title="后台定时检测更新与限流切节点"
                      summary="按设定频率在后台静默检查 GitHub Releases 新版本，有更新时会在顶栏显示醒目的「新版本」入口。若手动或自动检测遇到 GitHub API 403/429 限流，会自动切换代理节点重试。"
                      scenario="保持开启即可第一时间收到版本更新提示，无需手动频繁点击。"
                      recommend="开启（每 1 小时一次）"
                    />
                  </div>
                  <div className="setting-desc">
                    后台定时静默检查新版本；遇 GitHub API 限流自动切换可用节点重试
                  </div>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={settings.autoCheckUpdate ?? true}
                  className="switch"
                  onClick={(e) => {
                    e.stopPropagation();
                    onUpdateSettings({
                      ...settings,
                      autoCheckUpdate: !(settings.autoCheckUpdate ?? true),
                    });
                  }}
                >
                  <span className="switch-thumb" />
                </button>
              </div>

              {(settings.autoCheckUpdate ?? true) && (
                <div className="setting-row">
                  <div className="setting-info">
                    <div className="setting-title">检测频率</div>
                    <div className="setting-desc">每隔指定时间在后台静默检查一次</div>
                  </div>
                  <div style={{ width: 156 }}>
                    <SelectMenu
                      compact
                      ariaLabel="自动检测更新频率"
                      value={String(settings.updateCheckIntervalMins ?? 60)}
                      onChange={(v) =>
                        onUpdateSettings({
                          ...settings,
                          updateCheckIntervalMins: Number(v) || 60,
                        })
                      }
                      options={[
                        { value: "15", label: "每 15 分钟" },
                        { value: "30", label: "每 30 分钟" },
                        { value: "60", label: "每 1 小时 (推荐)" },
                        { value: "360", label: "每 6 小时" },
                        { value: "720", label: "每 12 小时" },
                        { value: "1440", label: "每 24 小时" },
                      ]}
                    />
                  </div>
                </div>
              )}
            </section>
          </div>

          {onApplySnapshot && onToast && (
            <BackupSyncCard
              webdav={webdav}
              onApplySnapshot={onApplySnapshot}
              onToast={onToast}
            />
          )}

          <div className="settings-group">
            <div className="settings-group-head">
              <h2 className="settings-group-title">故障维护</h2>
            </div>
            <section aria-label="故障维护" className="card setting-section">
              <div className="setting-row">
                <div className="setting-info">
                  <div className="setting-title">
                    <span>内核重启与缓存维护</span>
                    <HelpTip
                      title="清除缓存"
                      summary="清理内核运行时产生的 Fake-IP 映射表（cache.db）与历史节点选路缓存并重建内核会话。"
                      scenario="遇到域名解析异常、切换网络后部分网站打不开或内存占用偏高时使用。不会删除你的订阅、规则或设备策略。"
                      recommend="遇到解析异常时使用"
                    />
                  </div>
                  <div className="setting-desc">
                    异常时重启内核或清理 Fake-IP 缓存（保留全部订阅、分组与规则）
                  </div>
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    onClick={onRequestRestartCore}
                  >
                    {core.running ? "重启内核" : "启动内核"}
                  </button>
                  <button
                    type="button"
                    className="btn btn-soft-danger btn-sm"
                    onClick={onRequestClearCache}
                  >
                    清除缓存
                  </button>
                </div>
              </div>
            </section>
          </div>
        </div>
      )}

      {overrideModalOpen && (
        <Suspense fallback={null}>
          <GlobalOverrideModal
            open={overrideModalOpen}
            initialConfig={effectiveOverride}
            onClose={() => setOverrideModalOpen(false)}
            onSaved={(resp) => {
              onApplySnapshot?.(resp.state);
              const warnNote =
                resp.validation.warnings.length > 0
                  ? `（提示：${resp.validation.warnings[0]}）`
                  : "";
              onToast?.(
                resp.state.config.globalOverride?.enabled
                  ? `YAML 全局覆写已保存并热重载${warnNote}`
                  : "YAML 全局覆写已保存（当前未启用）"
              );
            }}
            onInspectGeneratedYaml={onInspectGeneratedYaml}
            onCopyText={onCopyText}
          />
        </Suspense>
      )}

      <Modal
        open={aiGuideModalOpen}
        title="Mio MCP 操作手册与 YAML 全局覆写文档"
        subtitle="由当前运行实例实时生成（对应 MCP Resource: mio://guide/full 与 mio://guide/yaml）"
        icon={<BookOpen size={17} />}
        size="wide"
        onClose={() => setAiGuideModalOpen(false)}
        footer={
          <>
            {onCopyText && aiGuideMd && (
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                onClick={() => onCopyText(aiGuideMd, "已复制完整 AI 接入文档 Markdown")}
              >
                <Copy size={13} />
                <span>复制完整 Markdown</span>
              </button>
            )}
            <button
              type="button"
              className="btn btn-primary btn-sm"
              onClick={() => setAiGuideModalOpen(false)}
            >
              关闭
            </button>
          </>
        }
      >
        <div className="override-guide-scroll">
          {loadingAiGuide ? (
            <div className="override-guide-loading">
              <Loader2 size={16} className="is-spinning" />
              <span>正在生成实时 AI 接入文档…</span>
            </div>
          ) : (
            <ChunkErrorBoundary compact>
              <Suspense
                fallback={
                  <div className="override-guide-loading">
                    <Loader2 size={16} className="is-spinning" />
                    <span>正在加载文档渲染器…</span>
                  </div>
                }
              >
                <MarkdownView content={aiGuideMd} />
              </Suspense>
            </ChunkErrorBoundary>
          )}
        </div>
      </Modal>
    </div>
  );
}
