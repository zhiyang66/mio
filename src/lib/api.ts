import { invoke } from "@tauri-apps/api/core";
import type {
  AppSettings,
  AppStateSnapshot,
  AppUpdateInfo,
  BackupExportResult,
  BackupInspectResult,
  BackupScopes,
  ConnectionsSnapshot,
  CoreUpdateInfo,
  CoreUpgradeResult,
  CustomNode,
  CustomProxyGroup,
  CustomRule,
  DevicePolicy,
  DownloadedUpdateResult,
  EnvironmentCheckItem,
  GlobalOverrideConfig,
  GlobalOverrideValidationResult,
  LanDeviceItem,
  LeakTestResult,
  LocalApiStatus,
  LogEntry,
  NodeExitProbeResult,
  OpenWrtUpgradeResult,
  ParsedNodePreview,
  ProxiesOverview,
  ProxyMode,
  RouteTestRequest,
  RouteTestResult,
  RuleProviderItem,
  RuleSetEntriesPage,
  RuleSetGlobalMatch,
  RouterDiagnosticsLog,
  RuntimeInfo,
  RuntimeMode,
  SaveGlobalOverrideResponse,
  SubscriptionInspection,
  SubscriptionYamlPayload,
  SystemAppProcess,
  TrafficSnapshot,
  TrafficStatsSnapshot,
  WebDavSyncConfig,
  WebDavSyncResult,
  WebDavTestResult,
} from "../types";

export const isTauri = (): boolean =>
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

const TOKEN_STORAGE_KEY = "mio_openwrt_token";

export class UnauthorizedError extends Error {
  constructor(message = "需要登录管理密码") {
    super(message);
    this.name = "UnauthorizedError";
  }
}

let currentRuntimeMode: RuntimeMode = isTauri() ? "desktop" : "preview";
let currentRuntimeInfo: RuntimeInfo | null = null;
let unauthorizedListener: (() => void) | null = null;

export function setUnauthorizedListener(fn: (() => void) | null): void {
  unauthorizedListener = fn;
}

export function getRuntimeMode(): RuntimeMode {
  return currentRuntimeMode;
}

export function getRuntimeInfo(): RuntimeInfo | null {
  return currentRuntimeInfo;
}

export function isOpenWrt(): boolean {
  return currentRuntimeMode === "openwrt";
}

export function getSavedToken(): string | null {
  try {
    return window.localStorage.getItem(TOKEN_STORAGE_KEY);
  } catch {
    return null;
  }
}

export function saveToken(token: string): void {
  try {
    window.localStorage.setItem(TOKEN_STORAGE_KEY, token);
  } catch {
    // ignore storage errors
  }
}

export function clearSavedToken(): void {
  try {
    window.localStorage.removeItem(TOKEN_STORAGE_KEY);
  } catch {
    // ignore
  }
}

async function owrtFetch<T>(
  path: string,
  init: RequestInit = {},
  allowUnauth = false
): Promise<T> {
  const headers = new Headers(init.headers || {});
  headers.set("X-Mio-Client", "1");
  if (init.body !== undefined && !headers.has("Content-Type")) {
    headers.set("Content-Type", "application/json");
  }
  const sentToken = getSavedToken();
  if (sentToken) {
    headers.set("Authorization", `Bearer ${sentToken}`);
  }
  const resp = await fetch(path, { ...init, headers });
  const rawText = await resp.text().catch(() => "");
  const tryParseJson = (): unknown => {
    if (!rawText.trim()) return null;
    try {
      return JSON.parse(rawText);
    } catch {
      return null;
    }
  };
  if (resp.status === 401) {
    // Only invalidate session if the token wasn't rotated by a newer successful login in flight
    const currentToken = getSavedToken();
    if (!allowUnauth && (currentToken === sentToken || !currentToken)) {
      clearSavedToken();
      unauthorizedListener?.();
    }
    const errBody = tryParseJson() as { error?: string } | null;
    throw new UnauthorizedError(errBody?.error || "登录会话已失效，请重新输入管理密码");
  }
  if (!resp.ok) {
    let msg = `请求失败 (HTTP ${resp.status})`;
    const data = tryParseJson() as { error?: string } | null;
    if (typeof data?.error === "string" && data.error.trim()) {
      msg = data.error;
    } else if (rawText.trim()) {
      msg = rawText.trim().slice(0, 200);
    }
    throw new Error(msg);
  }
  const ct = resp.headers.get("content-type") || "";
  if (ct.includes("application/json")) {
    return (tryParseJson() ?? {}) as T;
  }
  return rawText as unknown as T;
}

export async function initRuntime(): Promise<RuntimeInfo> {
  if (isTauri()) {
    currentRuntimeMode = "desktop";
    currentRuntimeInfo = {
      runtime: "desktop",
      version: "1.2.6",
      arch: "desktop",
      authRequired: false,
      authenticated: true,
      hasCore: true,
      tunReady: false,
    };
    return currentRuntimeInfo;
  }

  const controller = new AbortController();
  const timer = window.setTimeout(() => controller.abort(), 1800);
  try {
    const headers: Record<string, string> = {};
    const token = getSavedToken();
    if (token) headers.Authorization = `Bearer ${token}`;
    const resp = await fetch("/api/runtime", {
      headers,
      signal: controller.signal,
    });
    if (resp.ok) {
      const data = (await resp.json()) as RuntimeInfo;
      if (data && data.runtime === "openwrt") {
        currentRuntimeMode = "openwrt";
        currentRuntimeInfo = data;
        return data;
      }
    }
  } catch {
    // Not running behind kaze-openwrt; fall back to local browser preview mode
  } finally {
    window.clearTimeout(timer);
  }

  currentRuntimeMode = "preview";
  currentRuntimeInfo = {
    runtime: "preview",
    version: "1.2.6",
    arch: "preview",
    authRequired: false,
    authenticated: true,
    hasCore: true,
    tunReady: false,
  };
  return currentRuntimeInfo;
}

export async function openwrtLogin(password: string): Promise<string> {
  const res = await owrtFetch<{ token: string }>(
    "/api/auth/login",
    {
      method: "POST",
      body: JSON.stringify({ password }),
    },
    true
  );
  saveToken(res.token);
  if (currentRuntimeInfo) {
    currentRuntimeInfo = { ...currentRuntimeInfo, authenticated: true };
  }
  return res.token;
}

export async function openwrtLogout(): Promise<void> {
  if (isOpenWrt()) {
    await owrtFetch("/api/auth/logout", { method: "POST" }, true).catch(() => {});
  }
  clearSavedToken();
  if (currentRuntimeInfo) {
    currentRuntimeInfo = { ...currentRuntimeInfo, authenticated: false };
  }
}

const SAMPLE_YAML = `mixed-port: 7897
allow-lan: false
mode: rule
log-level: info
proxies:
  - name: "HK-01 香港专线"
    type: ss
    server: hk01.example.com
    port: 443
    cipher: aes-256-gcm
    password: "********"
  - name: "SG-01 新加坡专线"
    type: trojan
    server: sg01.example.com
    port: 443
    password: "********"
`;

const GB = 1024 * 1024 * 1024;
const PREVIEW_EXPIRE_24D = Math.floor(Date.now() / 1000) + 24 * 86400;
const PREVIEW_EXPIRE_5D = Math.floor(Date.now() / 1000) + 5 * 86400;

let previewState: AppStateSnapshot = {
  config: {
    settings: {
      mixedPort: 7897,
      controllerPort: 19097,
      controllerSecret: "kaze-local-token",
      mode: "rule",
      allowLan: false,
      ipv6: false,
      enableTun: false,
      systemProxy: true,
      autoStartCore: true,
      launchAtLogin: false,
      autoCloseConnections: true,
      testUrl: "https://www.gstatic.com/generate_204",
      urlTestInterval: 3600,
      avoidHighRateInAuto: true,
      resolveCnIpForDirect: true,
      extraExcludeKeywords: [],
      keepNodeKeywords: [],
      theme: "light",
      bypassDomains: ["localhost", "127.0.0.0/8", "10.0.0.0/8", "192.168.0.0/16"],
      useClientRules: true,
      activeSingleSubId: "sub-01",
      logLevel: "info",
      tunStack: "mixed",
      dnsFakeIp: true,
      autoCheckUpdate: true,
      updateCheckIntervalMins: 60,
      localApiEnabled: false,
      localApiPort: 19198,
      localApiToken: "mio-preview-token-8f3c2d9a1b4e",
      localApiAllowLan: false,
    },
    subscriptions: [
      {
        id: "sub-01",
        name: "主订阅 Sub_01",
        kind: "http",
        url: "https://sub.example.com/api/v1/client/subscribe?token=9f8a1234",
        role: "primary",
        enabled: true,
        interval: 86400,
        prefix: "",
        updatedAt: "10 分钟前",
        trafficInfo: {
          upload: Math.round(6.4 * GB),
          download: Math.round(36.4 * GB),
          total: 200 * GB,
          expire: PREVIEW_EXPIRE_24D,
          source: "header",
        },
      },
      {
        id: "sub-02",
        name: "备用机场 Backup_HK",
        kind: "http",
        url: "https://backup.nodehub.io/clash/config?key=31bc9988",
        role: "backup",
        enabled: true,
        interval: 86400,
        prefix: "[备用] ",
        updatedAt: "昨天 21:30",
        trafficInfo: {
          upload: Math.round(14.2 * GB),
          download: Math.round(72.3 * GB),
          total: 100 * GB,
          expire: PREVIEW_EXPIRE_5D,
          source: "provider",
        },
      },
      {
        id: "sub-03",
        name: "自建节点 Self-Hosted",
        kind: "file",
        url: "self_hosted.yaml",
        role: "backup",
        enabled: false,
        interval: 86400,
        prefix: "[自建] ",
        updatedAt: "3 天前",
        trafficInfo: {
          upload: 0,
          download: 0,
          total: 0,
          expire: PREVIEW_EXPIRE_24D,
          remainingBytes: Math.round(148.5 * GB),
          source: "yaml",
        },
      },
    ],
    proxyGroups: [
      {
        id: "grp-proxy",
        name: "Proxy 节点选择",
        groupType: "select",
        testUrl: "https://www.gstatic.com/generate_204",
        interval: 300,
        subscriptionIds: [],
        filter: "",
        comment: "合并全部订阅，支持手选节点或自动策略",
      },
      {
        id: "grp-auto",
        name: "Auto 自动测速",
        groupType: "url-test",
        testUrl: "https://www.gstatic.com/generate_204",
        interval: 0,
        subscriptionIds: [],
        filter: "",
        comment: "定时自动切换最低延迟节点",
      },
      {
        id: "grp-failover",
        name: "自动容灾",
        groupType: "fallback",
        testUrl: "https://www.gstatic.com/generate_204",
        interval: 180,
        subscriptionIds: [],
        filter: "",
        comment: "主力机场全挂自动无缝切换至备用机场",
      },
      {
        id: "grp-ai",
        name: "AI 服务",
        groupType: "select",
        testUrl: "https://www.gstatic.com/generate_204",
        interval: 300,
        subscriptionIds: [],
        filter: "(?i)日本|新加坡|美国|台湾|JP|SG|US|TW",
        comment: "Antigravity / ChatGPT / Claude / Gemini / Google 全家桶海外原生线路",
      },
      {
        id: "grp-final",
        name: "Final 兜底",
        groupType: "select",
        testUrl: "https://www.gstatic.com/generate_204",
        interval: 300,
        subscriptionIds: [],
        filter: "",
        comment: "未命中任何规则的漏网流量兜底开关（独立于 GFW 与拖拽排序）",
      },
    ],
    rules: [
      {
        id: "rule-internal",
        ruleType: "DOMAIN-SUFFIX",
        payload: "internal.example.com",
        action: "DIRECT",
        enabled: true,
        comment: "内网服务直连，不经任何订阅",
        noResolve: false,
      },
      {
        id: "rule-openai",
        ruleType: "DOMAIN-SUFFIX",
        payload: "openai.com",
        action: "AI 服务",
        enabled: true,
        comment: "AI 接口走美日原生节点，避免风控",
        noResolve: false,
      },
      {
        id: "rule-github",
        ruleType: "DOMAIN-SUFFIX",
        payload: "github.com",
        action: "Proxy 节点选择",
        enabled: true,
        comment: "代码拉取与开源仓库",
        noResolve: false,
      },
      {
        id: "rule-lan",
        ruleType: "IP-CIDR",
        payload: "192.168.0.0/16",
        action: "DIRECT",
        enabled: true,
        comment: "局域网私有网段直连",
        noResolve: true,
      },
      {
        id: "builtin-private-ip",
        ruleType: "RULE-SET",
        payload: "private-ip",
        action: "DIRECT",
        enabled: true,
        comment: "局域网私有 IP 网段直连（跳过 DNS）",
        noResolve: true,
      },
      {
        id: "builtin-ads",
        ruleType: "RULE-SET",
        payload: "reject-ads",
        action: "REJECT",
        enabled: true,
        comment: "MetaCubeX 全量广告与追踪域名拦截集",
        noResolve: false,
      },
      {
        id: "builtin-ai-set",
        ruleType: "RULE-SET",
        payload: "ai-intl",
        action: "AI 服务",
        enabled: true,
        comment: "海外 AI 平台合集 (ChatGPT / Claude / Gemini / Copilot / Cursor)",
        noResolve: false,
      },
      {
        id: "builtin-google",
        ruleType: "RULE-SET",
        payload: "google",
        action: "AI 服务",
        enabled: true,
        comment: "Google 搜索、账号认证与云端全家桶",
        noResolve: false,
      },
      {
        id: "builtin-github",
        ruleType: "RULE-SET",
        payload: "github",
        action: "Proxy 节点选择",
        enabled: true,
        comment: "GitHub 代码拉取、Releases 与 Raw 镜像",
        noResolve: false,
      },
      {
        id: "builtin-cn-domain",
        ruleType: "RULE-SET",
        payload: "geosite-cn",
        action: "DIRECT",
        enabled: true,
        comment: "中国大陆常见站点与服务直连",
        noResolve: false,
      },
      {
        id: "builtin-cn-ip",
        ruleType: "RULE-SET",
        payload: "geoip-cn",
        action: "DIRECT",
        enabled: true,
        comment: "中国大陆 IP 段默认直连（跳过 DNS）",
        noResolve: true,
      },
    ],
    devicePolicies: [],
    customNodes: [
      {
        id: "cn-demo-1",
        name: "🇺🇸 美国住宅落地 · 链式",
        source: "uri",
        uri: "socks5://demo:pass@198.51.100.88:10808",
        protocol: "socks5",
        server: "198.51.100.88",
        port: 10808,
        sourceSubscriptionId: null,
        sourceNodeName: null,
        dialerProxy: "🇭🇰 HK-01 香港高速",
        targetGroups: ["AI 服务"],
        enabled: true,
        comment: "AI 纯净住宅出口（经香港高速中转）",
      },
    ],
    webdav: {
      url: "",
      username: "",
      password: "",
      fileName: "mio-sync.json",
      lastSyncAt: null,
      lastSyncAction: null,
      lastSyncDevice: null,
    },
    globalOverride: {
      enabled: false,
      yaml: "",
    },
  },
  core: {
    running: true,
    version: "v1.19.34",
    appVersion: "1.2.6",
    binaryPath: "src-tauri/binaries/mihomo-x86_64-unknown-linux-gnu",
    configPath: "~/.config/kaze/runtime/config.yaml",
    dataDir: "~/.config/kaze",
    pid: 12480,
    startedAt: Math.floor(Date.now() / 1000) - 3120,
    lastError: null,
    tunPermission: {
      ready: false,
      platform: "linux",
      message: "首次开启 TUN 将自动弹出系统管理员授权框",
      hintCommand: null,
    },
  },
};

let previewProxies: ProxiesOverview = {
  totalNodes: 13,
  providers: {
    "sub-01": 6,
    "sub-02": 7,
    "sub-03": 2,
  },
  subscriptionInfos: {
    "sub-01": {
      upload: Math.round(6.4 * GB),
      download: Math.round(36.4 * GB),
      total: 200 * GB,
      expire: PREVIEW_EXPIRE_24D,
      source: "header",
    },
    "sub-02": {
      upload: Math.round(14.2 * GB),
      download: Math.round(72.3 * GB),
      total: 100 * GB,
      expire: PREVIEW_EXPIRE_5D,
      source: "provider",
    },
    "sub-03": {
      upload: 0,
      download: 0,
      total: 0,
      expire: PREVIEW_EXPIRE_24D,
      remainingBytes: Math.round(148.5 * GB),
      source: "yaml",
    },
  },
  groups: [
    {
      name: "Proxy 节点选择",
      groupType: "Selector",
      now: "[主订阅 Sub_01] 🇭🇰 HK-01 香港专线",
      nodes: [
        { name: "Auto 自动测速", nodeType: "URLTest", delay: 24, alive: true },
        { name: "自动容灾", nodeType: "Fallback", delay: 24, alive: true },
        { name: "[主订阅 Sub_01] 🇭🇰 HK-01 香港专线", nodeType: "Shadowsocks", delay: 24, alive: true, subscriptionId: "sub-01", subscriptionName: "主订阅 Sub_01" },
        { name: "[主订阅 Sub_01] 🇭🇰 HK-02 香港 CN2", nodeType: "Trojan", delay: 32, alive: true, subscriptionId: "sub-01", subscriptionName: "主订阅 Sub_01" },
        { name: "[主订阅 Sub_01] 🇸🇬 SG-01 新加坡专线", nodeType: "Shadowsocks", delay: 45, alive: true, subscriptionId: "sub-01", subscriptionName: "主订阅 Sub_01" },
        { name: "[主订阅 Sub_01] 🇸🇬 SG-02 新加坡 CN2", nodeType: "Trojan", delay: 51, alive: true, subscriptionId: "sub-01", subscriptionName: "主订阅 Sub_01" },
        { name: "[主订阅 Sub_01] 🇯🇵 JP-01 东京高速", nodeType: "VMess", delay: 62, alive: true, subscriptionId: "sub-01", subscriptionName: "主订阅 Sub_01" },
        { name: "[主订阅 Sub_01] 🇯🇵 JP-02 大阪原生", nodeType: "Trojan", delay: 68, alive: true, subscriptionId: "sub-01", subscriptionName: "主订阅 Sub_01" },
        { name: "[备用机场 Backup_HK] 🇹🇼 TW-01 台北 Hinet", nodeType: "Trojan", delay: 41, alive: true, subscriptionId: "sub-02", subscriptionName: "备用机场 Backup_HK" },
        { name: "[备用机场 Backup_HK] 🇺🇸 US-01 洛杉矶 CN2", nodeType: "VLESS", delay: 148, alive: true, subscriptionId: "sub-02", subscriptionName: "备用机场 Backup_HK" },
        { name: "[备用机场 Backup_HK] 🇬🇧 UK-01 伦敦直连", nodeType: "Trojan", delay: 215, alive: true, subscriptionId: "sub-02", subscriptionName: "备用机场 Backup_HK" },
        { name: "[备用机场 Backup_HK] 🇩🇪 DE-01 法兰克福", nodeType: "VLESS", delay: 238, alive: true, subscriptionId: "sub-02", subscriptionName: "备用机场 Backup_HK" },
        { name: "[备用机场 Backup_HK] 🇰🇷 KR-01 首尔节点", nodeType: "Hysteria2", delay: 76, alive: true, subscriptionId: "sub-02", subscriptionName: "备用机场 Backup_HK" },
        { name: "[备用机场 Backup_HK] 🇦🇺 AU-01 悉尼节点", nodeType: "Shadowsocks", delay: 342, alive: true, subscriptionId: "sub-02", subscriptionName: "备用机场 Backup_HK" },
        { name: "[备用机场 Backup_HK] 🇳🇱 NL-01 阿姆斯特丹", nodeType: "Trojan", delay: null, alive: false, subscriptionId: "sub-02", subscriptionName: "备用机场 Backup_HK" },
        { name: "DIRECT", nodeType: "Direct", delay: 1, alive: true },
      ],
    },
    {
      name: "Auto 自动测速",
      groupType: "URLTest",
      now: "HK-01 香港专线",
      nodes: [
        { name: "HK-01 香港专线", nodeType: "Shadowsocks", delay: 24, alive: true },
        { name: "HK-02 香港 CN2", nodeType: "Trojan", delay: 32, alive: true },
        { name: "SG-01 新加坡专线", nodeType: "Shadowsocks", delay: 45, alive: true },
        { name: "JP-01 东京高速", nodeType: "VMess", delay: 62, alive: true },
        { name: "US-01 洛杉矶", nodeType: "VLESS", delay: 118, alive: true },
      ],
    },
    {
      name: "自动容灾",
      groupType: "Fallback",
      now: "主力自动",
      nodes: [
        { name: "主力自动", nodeType: "URLTest", delay: 24, alive: true },
        { name: "备用自动", nodeType: "URLTest", delay: 49, alive: true },
      ],
    },
    {
      name: "AI 服务",
      groupType: "Selector",
      now: "JP-01 东京高速",
      nodes: [
        { name: "JP-01 东京高速", nodeType: "VMess", delay: 62, alive: true },
        { name: "SG-01 新加坡专线", nodeType: "Shadowsocks", delay: 45, alive: true },
        { name: "US-01 洛杉矶", nodeType: "VLESS", delay: 118, alive: true },
      ],
    },
    {
      name: "Final 兜底",
      groupType: "Selector",
      now: "Proxy 节点选择",
      nodes: [
        { name: "Proxy 节点选择", nodeType: "Selector", delay: 24, alive: true },
        { name: "DIRECT", nodeType: "Direct", delay: 1, alive: true },
        { name: "Auto 自动测速", nodeType: "URLTest", delay: 24, alive: true },
      ],
    },
  ],
  filteredNodes: [
    { name: "[主订阅 Sub_01] 剩余流量：157.2 GB", provider: "主订阅 Sub_01", reason: "信息/公告节点" },
    { name: "[主订阅 Sub_01] 官网最新地址: https://example.com", provider: "主订阅 Sub_01", reason: "信息/公告节点" },
    { name: "[备用机场 Backup_HK] 到期时间：2027-01-15", provider: "备用机场 Backup_HK", reason: "信息/公告节点" },
  ],
};

const PREVIEW_INITIAL_FILTERED_NODES = structuredClone(previewProxies.filteredNodes ?? []);

previewProxies.allNodes = previewProxies.groups[0].nodes
  .filter((n) => Boolean(n.subscriptionId))
  .map((n) => ({ ...n }));

const previewDelayHistory: Record<string, { at: number; ms: number }[]> = {};

function seedPreviewDelayHistory(name: string): { at: number; ms: number }[] {
  if (!previewDelayHistory[name]) {
    const node = previewProxies.allNodes?.find((n) => n.name === name)
      ?? previewProxies.groups.flatMap((g) => g.nodes).find((n) => n.name === name);
    const base = typeof node?.delay === "number" && node.delay > 0 ? node.delay : 48;
    const nowSec = Math.floor(Date.now() / 1000);
    const offsets = [-6, 4, -2, 8, -4, 0];
    previewDelayHistory[name] = offsets.map((delta, i) => ({
      at: nowSec - (offsets.length - 1 - i) * 900,
      ms: node?.delay === null && i === offsets.length - 1 ? 0 : Math.max(8, base + delta),
    }));
  }
  return previewDelayHistory[name];
}

function makePreviewBadgeSvg(bg: string, fg: string, label: string, accent?: string): string {
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0%" stop-color="${bg}"/><stop offset="100%" stop-color="${accent ?? bg}"/></linearGradient></defs><rect width="32" height="32" rx="8" fill="url(#g)"/><text x="16" y="21" text-anchor="middle" font-family="system-ui,-apple-system,sans-serif" font-size="${label.length > 2 ? 10 : 13}" font-weight="700" fill="${fg}">${label}</text></svg>`;
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

const PREVIEW_APP_ICONS: Record<string, string> = {
  chrome: makePreviewBadgeSvg("#2563eb", "#ffffff", "Ch", "#16a34a"),
  antigravity: makePreviewBadgeSvg("#4f46e5", "#ffffff", "AG", "#0ea5e9"),
  chatgpt: makePreviewBadgeSvg("#10a37f", "#ffffff", "AI", "#0d9488"),
  feishu: makePreviewBadgeSvg("#00d6b9", "#0f172a", "飞", "#3370ff"),
  wechat: makePreviewBadgeSvg("#07c160", "#ffffff", "微", "#059669"),
  firefox: makePreviewBadgeSvg("#f97316", "#ffffff", "Fx", "#7c3aed"),
  idea: makePreviewBadgeSvg("#ec4899", "#ffffff", "IJ", "#3b82f6"),
  openidea: makePreviewBadgeSvg("#ec4899", "#ffffff", "IJ", "#3b82f6"),
  telegram: makePreviewBadgeSvg("#229ed9", "#ffffff", "TG", "#0284c7"),
  vscode: makePreviewBadgeSvg("#007acc", "#ffffff", "VS", "#0284c7"),
  code: makePreviewBadgeSvg("#007acc", "#ffffff", "VS", "#0284c7"),
  curl: makePreviewBadgeSvg("#334155", "#f8fafc", ">_", "#0f172a"),
  git: makePreviewBadgeSvg("#f05032", "#ffffff", "Gt", "#dc2626"),
  docker: makePreviewBadgeSvg("#1d63ed", "#ffffff", "Dk", "#0284c7"),
};

function getPreviewAppIcon(key: string): string | null {
  const norm = key.trim().toLowerCase().replace(/\.exe$/i, "");
  if (!norm) return null;
  if (PREVIEW_APP_ICONS[norm]) return PREVIEW_APP_ICONS[norm];
  for (const [k, v] of Object.entries(PREVIEW_APP_ICONS)) {
    if (norm.includes(k)) return v;
  }
  return null;
}

let previewConnections: ConnectionsSnapshot = {
  downloadTotal: 1_564_000_000,
  uploadTotal: 142_800_000,
  memory: 42_600_000,
  connections: [
    {
      id: "c-1",
      host: "api.internal.example.com",
      dstPort: "443",
      network: "TCP",
      connType: "HTTPS",
      process: "Google Chrome",
      processPath: "/opt/google/chrome/chrome",
      rule: "DomainSuffix",
      rulePayload: "internal.example.com",
      chains: ["DIRECT"],
      upload: 42_100,
      download: 628_400,
      start: new Date(Date.now() - 84_000).toISOString(),
    },
    {
      id: "c-2",
      host: "api.github.com",
      dstPort: "443",
      network: "TCP",
      connType: "HTTPS",
      process: "git-remote-https",
      processPath: "/usr/lib/git-core/git-remote-https",
      rule: "DomainSuffix",
      rulePayload: "github.com",
      chains: ["Proxy 节点选择", "HK-01 香港专线"],
      upload: 184_500,
      download: 48_200_000,
      start: new Date(Date.now() - 134_000).toISOString(),
    },
    {
      id: "c-3",
      host: "daily-cloudcode-pa.googleapis.com",
      dstPort: "443",
      network: "TCP",
      connType: "HTTPS",
      process: "language_server_linux_x64",
      processPath: "/usr/share/antigravity/resources/app/extensions/antigravity/bin/language_server_linux_x64",
      rule: "RuleSet",
      rulePayload: "google",
      chains: ["AI 服务", "JP-01 东京高速"],
      upload: 96_200,
      download: 12_600_000,
      start: new Date(Date.now() - 45_000).toISOString(),
    },
    {
      id: "c-4",
      host: "www.youtube.com",
      dstPort: "443",
      network: "TCP",
      connType: "HTTPS",
      process: "Google Chrome Helper (Network)",
      processPath: "/opt/google/chrome/chrome",
      rule: "RuleSet",
      rulePayload: "youtube",
      chains: ["Streaming 流媒体", "HK-01 香港专线"],
      upload: 420_000,
      download: 142_000_000,
      start: new Date(Date.now() - 848_000).toISOString(),
    },
    {
      id: "c-5",
      host: "192.168.1.1",
      dstPort: "53",
      network: "UDP",
      connType: "DNS",
      process: "systemd-resolved",
      rule: "IPCIDR",
      rulePayload: "192.168.0.0/16",
      chains: ["DIRECT"],
      upload: 8_400,
      download: 14_200,
      start: new Date(Date.now() - 3120_000).toISOString(),
    },
  ],
};

const previewSystemProcesses: SystemAppProcess[] = [
  {
    key: "chrome",
    name: "Google Chrome",
    ruleProcessName: "chrome",
    exePath: "/opt/google/chrome/chrome",
    processCount: 42,
    memoryBytes: 2_480_000_000,
    childNames: ["chrome", "google-chrome"],
  },
  {
    key: "antigravity",
    name: "Antigravity",
    ruleProcessName: "antigravity",
    exePath: "/usr/share/antigravity/antigravity",
    processCount: 23,
    memoryBytes: 1_860_000_000,
    childNames: ["antigravity", "language_server_linux_x64"],
  },
  {
    key: "chatgpt",
    name: "ChatGPT",
    ruleProcessName: "ChatGPT",
    exePath: "/opt/ChatGPT/ChatGPT",
    processCount: 18,
    memoryBytes: 1_240_000_000,
    childNames: ["chatgpt"],
  },
  {
    key: "feishu",
    name: "飞书 (Feishu)",
    ruleProcessName: "feishu",
    exePath: "/opt/bytedance/feishu/feishu",
    processCount: 16,
    memoryBytes: 1_120_000_000,
    childNames: ["feishu", "lark"],
  },
  {
    key: "wechat",
    name: "微信 (WeChat)",
    ruleProcessName: "wechat",
    exePath: "/usr/bin/wechat",
    processCount: 15,
    memoryBytes: 980_000_000,
    childNames: ["wechat", "weixin"],
  },
  {
    key: "firefox",
    name: "Firefox",
    ruleProcessName: "firefox",
    exePath: "/usr/lib64/firefox/firefox",
    processCount: 10,
    memoryBytes: 760_000_000,
    childNames: ["firefox", "firefox-bin"],
  },
  {
    key: "idea",
    name: "IntelliJ IDEA",
    ruleProcessName: "openidea",
    exePath: "/opt/idea/bin/openidea",
    processCount: 14,
    memoryBytes: 2_120_000_000,
    childNames: ["openidea", "idea"],
  },
  {
    key: "telegram",
    name: "Telegram",
    ruleProcessName: "Telegram",
    exePath: "/usr/bin/Telegram",
    processCount: 1,
    memoryBytes: 420_000_000,
    childNames: ["telegram", "telegram-desktop"],
  },
  {
    key: "vscode",
    name: "VS Code",
    ruleProcessName: "code",
    exePath: "/usr/share/code/code",
    processCount: 9,
    memoryBytes: 680_000_000,
    childNames: ["code", "code helper"],
  },
];

let previewRuleProviders: RuleProviderItem[] = [
  { name: "private-domain", behavior: "domain", ruleCount: 84, updatedAt: null, vehicleType: "Builtin" },
  { name: "private-ip", behavior: "ipcidr", ruleCount: 28, updatedAt: null, vehicleType: "Builtin" },
  { name: "reject-ads", behavior: "domain", ruleCount: 68420, updatedAt: "1 天前", vehicleType: "HTTP" },
  { name: "ai-intl", behavior: "domain", ruleCount: 227, updatedAt: "2 小时前", vehicleType: "HTTP" },
  { name: "github", behavior: "domain", ruleCount: 62, updatedAt: null, vehicleType: "Builtin" },
  { name: "youtube", behavior: "domain", ruleCount: 41, updatedAt: null, vehicleType: "Builtin" },
  { name: "netflix", behavior: "domain", ruleCount: 24, updatedAt: null, vehicleType: "Builtin" },
  { name: "disney", behavior: "domain", ruleCount: 29, updatedAt: null, vehicleType: "Builtin" },
  { name: "tiktok", behavior: "domain", ruleCount: 46, updatedAt: null, vehicleType: "Builtin" },
  { name: "spotify", behavior: "domain", ruleCount: 22, updatedAt: null, vehicleType: "Builtin" },
  { name: "telegram-domain", behavior: "domain", ruleCount: 38, updatedAt: null, vehicleType: "Builtin" },
  { name: "telegram-ip", behavior: "ipcidr", ruleCount: 12, updatedAt: null, vehicleType: "Builtin" },
  { name: "discord", behavior: "domain", ruleCount: 31, updatedAt: null, vehicleType: "Builtin" },
  { name: "twitter", behavior: "domain", ruleCount: 35, updatedAt: null, vehicleType: "Builtin" },
  { name: "apple-cn", behavior: "domain", ruleCount: 58, updatedAt: null, vehicleType: "Builtin" },
  { name: "apple", behavior: "domain", ruleCount: 214, updatedAt: null, vehicleType: "Builtin" },
  { name: "microsoft-cn", behavior: "domain", ruleCount: 64, updatedAt: null, vehicleType: "Builtin" },
  { name: "microsoft", behavior: "domain", ruleCount: 318, updatedAt: null, vehicleType: "Builtin" },
  { name: "steam-cn", behavior: "domain", ruleCount: 26, updatedAt: null, vehicleType: "Builtin" },
  { name: "steam", behavior: "domain", ruleCount: 44, updatedAt: null, vehicleType: "Builtin" },
  { name: "bilibili", behavior: "domain", ruleCount: 53, updatedAt: null, vehicleType: "Builtin" },
  { name: "google", behavior: "domain", ruleCount: 486, updatedAt: "2 小时前", vehicleType: "HTTP" },
  { name: "gfw", behavior: "domain", ruleCount: 5920, updatedAt: null, vehicleType: "Builtin" },
  { name: "geosite-cn", behavior: "domain", ruleCount: 110177, updatedAt: "2 小时前", vehicleType: "HTTP" },
  { name: "geoip-cn", behavior: "ipcidr", ruleCount: 5402, updatedAt: "2 小时前", vehicleType: "HTTP" },
];

const PREVIEW_RULESET_SAMPLES: Record<string, string[]> = {
  "geosite-cn": [
    "+.baidu.com",
    "+.taobao.com",
    "+.jd.com",
    "+.qq.com",
    "+.weixin.qq.com",
    "+.feishu.cn",
    "+.aliyun.com",
    "+.bilibili.com",
    "+.zhihu.com",
    "+.douyin.com",
    "+.xiaohongshu.com",
    "+.meituan.com",
    "+.163.com",
    "+.sina.com.cn",
    "cn.bing.com",
    "www.baidu.com",
  ],
  "geoip-cn": [
    "114.112.0.0/14",
    "114.114.114.0/24",
    "223.5.5.0/24",
    "119.29.29.0/24",
    "1.2.4.0/24",
    "36.96.0.0/11",
    "58.16.0.0/13",
    "2408:8000::/20",
  ],
  "ai-intl": [
    "+.openai.com",
    "+.chatgpt.com",
    "+.claude.ai",
    "+.anthropic.com",
    "+.gemini.google.com",
    "+.perplexity.ai",
    "+.cursor.sh",
    "api.openai.com",
  ],
  google: [
    "+.google.com",
    "+.googleapis.com",
    "+.gstatic.com",
    "+.googleusercontent.com",
    "+.gmail.com",
  ],
  "reject-ads": [
    "+.doubleclick.net",
    "+.googlesyndication.com",
    "+.adservice.google.com",
    "+.umeng.com",
  ],
  github: ["+.github.com", "+.githubusercontent.com", "+.githubassets.com", "+.ghcr.io"],
  youtube: ["+.youtube.com", "+.googlevideo.com", "+.ytimg.com", "youtu.be"],
  netflix: ["+.netflix.com", "+.nflxvideo.net", "+.nflximg.net"],
  "telegram-ip": ["91.108.4.0/22", "91.108.56.0/22", "149.154.160.0/20", "2001:67c:4e8::/48"],
  "private-ip": ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "fc00::/7"],
};

let previewLogs: LogEntry[] = [
  { time: "15:10:01", level: "info", message: "启动 Mihomo 内核 v1.19.34 (amd64)" },
  { time: "15:10:01", level: "info", message: "HTTP/SOCKS5 mixed inbound listening at 127.0.0.1:7897" },
  { time: "15:10:02", level: "info", message: "Rule match: DOMAIN-SUFFIX internal.example.com -> DIRECT" },
  { time: "15:10:05", level: "info", message: "Health check ok: Auto 自动测速 -> HK-01 香港专线 (24ms)" },
];

let previewTrafficCleared = false;

function formatLocalYmd(d: Date): string {
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${y}-${m}-${day}`;
}

export const api = {
  async getAppState(): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("get_app_state");
    if (isOpenWrt()) return owrtFetch<AppStateSnapshot>("/api/state");
    return structuredClone(previewState);
  },
  async startCore(): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("start_core");
    if (isOpenWrt()) return owrtFetch<AppStateSnapshot>("/api/core/start", { method: "POST" });
    previewState.core.running = true;
    return structuredClone(previewState);
  },
  async restartCore(): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("restart_core");
    if (isOpenWrt()) return owrtFetch<AppStateSnapshot>("/api/core/restart", { method: "POST" });
    return structuredClone(previewState);
  },
  async clearCache(): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("clear_cache");
    if (isOpenWrt()) return owrtFetch<AppStateSnapshot>("/api/core/clear-cache", { method: "POST" });
    previewConnections.connections = [];
    return structuredClone(previewState);
  },
  async openConfigDir(): Promise<void> {
    if (isTauri()) return invoke("open_config_dir");
  },
  async setMode(mode: ProxyMode): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("set_mode", { mode });
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>("/api/mode", {
        method: "POST",
        body: JSON.stringify({ mode }),
      });
    }
    previewState.config.settings.mode = mode;
    return structuredClone(previewState);
  },
  async toggleSystemProxy(enable: boolean): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("toggle_system_proxy", { enable });
    if (isOpenWrt()) return this.getAppState();
    previewState.config.settings.systemProxy = enable;
    return structuredClone(previewState);
  },
  async toggleAutostart(enable: boolean): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("toggle_autostart", { enable });
    if (isOpenWrt()) return this.getAppState();
    previewState.config.settings.launchAtLogin = enable;
    return structuredClone(previewState);
  },
  async tunPreflight(): Promise<string | null> {
    return isTauri() ? invoke<string | null>("tun_preflight") : null;
  },
  async getEnvironmentChecks(): Promise<EnvironmentCheckItem[]> {
    return isTauri() ? invoke<EnvironmentCheckItem[]>("get_environment_checks") : [];
  },
  async openHotspotSettings(): Promise<void> {
    if (isTauri()) await this.openExternalUrl("ms-settings:network-mobilehotspot");
  },
  async toggleTun(enable: boolean): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("toggle_tun", { enable });
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>("/api/tun", {
        method: "POST",
        body: JSON.stringify({ enable }),
      });
    }
    previewState.config.settings.enableTun = enable;
    if (enable) {
      previewState.core.tunPermission.ready = true;
      previewState.core.tunPermission.message = "已授权，可直接开启 TUN";
    }
    return structuredClone(previewState);
  },
  async grantTunPermission(): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("grant_tun_permission");
    if (isOpenWrt()) return this.getAppState();
    previewState.core.tunPermission.ready = true;
    previewState.core.tunPermission.message = "已授权，可直接开启 TUN";
    return structuredClone(previewState);
  },
  async updateSettings(settings: AppSettings): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("update_settings", { settings });
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>("/api/settings", {
        method: "POST",
        body: JSON.stringify(settings),
      });
    }
    previewState.config.settings = settings;
    const keeps = (settings.keepNodeKeywords ?? []).map((k) => k.trim().toLowerCase()).filter(Boolean);
    const extras = (settings.extraExcludeKeywords ?? []).map((k) => k.trim().toLowerCase()).filter(Boolean);
    const baseFiltered = PREVIEW_INITIAL_FILTERED_NODES.filter(
      (item) => !keeps.some((kw) => item.name.toLowerCase().includes(kw))
    );
    const extraFiltered = (previewProxies.allNodes ?? [])
      .filter((n) => {
        const lower = n.name.toLowerCase();
        if (keeps.some((kw) => lower.includes(kw))) return false;
        return extras.some((kw) => lower.includes(kw));
      })
      .map((n) => ({
        name: n.name,
        provider: n.subscriptionName || "",
        reason: `自定义排除: ${extras.find((kw) => n.name.toLowerCase().includes(kw)) || ""}`,
      }));
    previewProxies.filteredNodes = [...baseFiltered, ...extraFiltered];
    return structuredClone(previewState);
  },
  async importUrlSubscription(
    url: string,
    name?: string,
    updateProxy?: string | null
  ): Promise<AppStateSnapshot> {
    const cleanProxy = updateProxy?.trim() ? updateProxy.trim() : null;
    if (isTauri()) {
      return invoke("import_url_subscription", {
        url,
        name: name ?? null,
        updateProxy: cleanProxy,
      });
    }
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>("/api/subscriptions/import-url", {
        method: "POST",
        body: JSON.stringify({
          url,
          name: name ?? null,
          updateProxy: cleanProxy,
        }),
      });
    }
    const id = `sub-${Date.now().toString(36)}`;
    previewState.config.subscriptions.push({
      id,
      name: name || new URL(url).hostname,
      kind: "http",
      url,
      role: "primary",
      enabled: true,
      interval: 86400,
      prefix: "",
      updatedAt: "刚刚",
      updateProxy: cleanProxy,
    });
    return structuredClone(previewState);
  },
  async saveUploadedSubscription(params: {
    id: string;
    name: string;
    filename: string;
    content: string;
    role: "primary" | "backup";
    prefix: string;
    enableNow: boolean;
  }): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("save_uploaded_subscription", params);
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>("/api/subscriptions/upload", {
        method: "POST",
        body: JSON.stringify(params),
      });
    }
    const id = params.id || `sub-${Date.now().toString(36)}`;
    previewState.config.subscriptions.push({
      id,
      name: params.name,
      kind: "file",
      url: params.filename,
      role: params.role,
      enabled: params.enableNow,
      interval: 86400,
      prefix: params.prefix,
      updatedAt: "刚刚",
    });
    return structuredClone(previewState);
  },
  async getSubscriptionYaml(id: string): Promise<SubscriptionYamlPayload> {
    if (isTauri()) return invoke("get_subscription_yaml", { id });
    if (isOpenWrt()) {
      return owrtFetch<SubscriptionYamlPayload>(
        `/api/subscriptions/${encodeURIComponent(id)}/yaml`
      );
    }
    const sub =
      previewState.config.subscriptions.find((s) => s.id === id) ||
      previewState.config.subscriptions[0];
    return {
      subscription: structuredClone(sub),
      filePath: `~/.config/kaze/runtime/providers/${id}.yaml`,
      content: SAMPLE_YAML,
      sizeBytes: SAMPLE_YAML.length,
    };
  },
  async saveSubscriptionYaml(params: {
    id: string;
    name: string;
    url: string;
    interval: number;
    yamlContent: string;
    updateProxy?: string | null;
  }): Promise<AppStateSnapshot> {
    if (isTauri()) {
      return invoke("save_subscription_yaml", {
        ...params,
        ...(params.updateProxy !== undefined
          ? { updateProxy: params.updateProxy ?? "" }
          : {}),
      });
    }
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>(
        `/api/subscriptions/${encodeURIComponent(params.id)}/yaml`,
        {
          method: "PUT",
          body: JSON.stringify({
            name: params.name,
            url: params.url,
            interval: params.interval,
            yamlContent: params.yamlContent,
            ...(params.updateProxy !== undefined
              ? { updateProxy: params.updateProxy ?? "" }
              : {}),
          }),
        }
      );
    }
    const target = previewState.config.subscriptions.find((s) => s.id === params.id);
    if (target) {
      target.name = params.name;
      if (target.kind === "http") {
        target.url = params.url;
        if (params.updateProxy !== undefined) {
          target.updateProxy = params.updateProxy?.trim() || null;
        }
      }
      target.interval = params.interval;
      target.updatedAt = "刚刚";
    }
    return structuredClone(previewState);
  },
  async setSubscriptionUpdateProxy(
    id: string,
    updateProxy: string | null
  ): Promise<AppStateSnapshot> {
    const cleanProxy = updateProxy?.trim() ? updateProxy.trim() : null;
    if (isTauri()) {
      return invoke("set_subscription_update_proxy", {
        id,
        updateProxy: cleanProxy,
      });
    }
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>(
        `/api/subscriptions/${encodeURIComponent(id)}/update-proxy`,
        {
          method: "PUT",
          body: JSON.stringify({ updateProxy: cleanProxy }),
        }
      );
    }
    const target = previewState.config.subscriptions.find((s) => s.id === id);
    if (target && target.kind === "http") {
      target.updateProxy = cleanProxy;
    }
    return structuredClone(previewState);
  },
  async activateSingleSubscription(id: string): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("activate_single_subscription", { id });
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>(
        `/api/subscriptions/${encodeURIComponent(id)}/activate`,
        { method: "POST" }
      );
    }
    previewState.config.settings.activeSingleSubId = id;
    return structuredClone(previewState);
  },
  async inspectSubscriptionConfig(id: string): Promise<SubscriptionInspection> {
    if (isTauri()) return invoke("inspect_subscription_config", { id });
    if (isOpenWrt()) {
      return owrtFetch<SubscriptionInspection>(
        `/api/subscriptions/${encodeURIComponent(id)}/inspect`
      );
    }
    const name = previewState.config.subscriptions.find((s) => s.id === id)?.name || "订阅";
    return {
      groups: [
        { name: `${name} · 主选择`, groupType: "select", count: 16 },
        { name: `${name} · 自动测速`, groupType: "url-test", count: 16 },
      ],
      rules: [
        { ruleType: "DOMAIN-SUFFIX", payload: "google.com", target: `${name} · 主选择` },
        { ruleType: "GEOIP", payload: "CN", target: "DIRECT" },
        { ruleType: "MATCH", payload: "*", target: `${name} · 主选择` },
      ],
      totalRules: 3,
    };
  },
  async deleteSubscription(id: string): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("delete_subscription", { id });
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>(
        `/api/subscriptions/${encodeURIComponent(id)}`,
        { method: "DELETE" }
      );
    }
    previewState.config.subscriptions = previewState.config.subscriptions.filter(
      (s) => s.id !== id
    );
    return structuredClone(previewState);
  },
  async toggleSubscription(id: string, enabled: boolean): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("toggle_subscription", { id, enabled });
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>(
        `/api/subscriptions/${encodeURIComponent(id)}/toggle`,
        {
          method: "POST",
          body: JSON.stringify({ enabled }),
        }
      );
    }
    const target = previewState.config.subscriptions.find((s) => s.id === id);
    if (target) target.enabled = enabled;
    return structuredClone(previewState);
  },
  async refreshSubscription(
    id: string,
    updateProxy?: string | null
  ): Promise<AppStateSnapshot> {
    const cleanProxy = updateProxy?.trim() ? updateProxy.trim() : null;
    if (isTauri()) {
      return invoke("refresh_subscription", {
        id,
        updateProxy: cleanProxy,
      });
    }
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>(
        `/api/subscriptions/${encodeURIComponent(id)}/refresh`,
        {
          method: "POST",
          body: JSON.stringify({ updateProxy: cleanProxy }),
        }
      );
    }
    const target = previewState.config.subscriptions.find((s) => s.id === id);
    if (target) target.updatedAt = "刚刚";
    return structuredClone(previewState);
  },
  async refreshProviders(): Promise<number> {
    if (isTauri()) return invoke("refresh_providers");
    if (isOpenWrt()) {
      return owrtFetch<number>("/api/providers/refresh", { method: "POST" });
    }
    return previewState.config.subscriptions.filter((s) => s.enabled).length;
  },
  async saveProxyGroup(group: CustomProxyGroup): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("save_proxy_group", { group });
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>("/api/proxy-groups/save", {
        method: "POST",
        body: JSON.stringify(group),
      });
    }
    const id = group.id || `grp-${Date.now().toString(36)}`;
    const cleanedNodes = Array.from(
      new Set((group.selectedNodes ?? []).map((n) => n.trim()).filter(Boolean))
    );
    const next: CustomProxyGroup = {
      ...group,
      id,
      name: group.name.trim(),
      selectedNodes: cleanedNodes,
      filter: cleanedNodes.length > 0 ? "" : group.filter,
    };
    const idx = previewState.config.proxyGroups.findIndex((g) => g.id === id);
    const oldName = idx >= 0 ? previewState.config.proxyGroups[idx].name : null;
    if (idx >= 0) previewState.config.proxyGroups[idx] = next;
    else previewState.config.proxyGroups.push(next);

    // Keep previewProxies.groups live-synced so newly created/edited groups render immediately
    const physicalPool = (
      previewProxies.allNodes && previewProxies.allNodes.length > 0
        ? previewProxies.allNodes
        : previewProxies.groups[0]?.nodes.filter(
            (n) =>
              n.nodeType !== "URLTest" &&
              n.nodeType !== "Fallback" &&
              n.nodeType !== "Direct" &&
              n.nodeType !== "Selector"
          ) || []
    );
    const groupTypeLabel =
      next.groupType === "url-test"
        ? "URLTest"
        : next.groupType === "fallback"
          ? "Fallback"
          : next.groupType === "load-balance"
            ? "LoadBalance"
            : "Selector";
    let matchedNodes = physicalPool;
    if (cleanedNodes.length > 0) {
      const selSet = new Set(cleanedNodes);
      matchedNodes = physicalPool.filter((n) => selSet.has(n.name));
    } else {
      if (next.subscriptionIds.length > 0) {
        const subSet = new Set(next.subscriptionIds);
        matchedNodes = matchedNodes.filter(
          (n) => n.subscriptionId && subSet.has(n.subscriptionId)
        );
      }
      if (next.filter.trim()) {
        try {
          const pat = next.filter.trim().replace(/^\(\?i\)/, "");
          const re = new RegExp(pat, "i");
          matchedNodes = matchedNodes.filter((n) => re.test(n.name));
        } catch {
          // ignore invalid regex in preview
        }
      }
    }
    const liveGroup = {
      name: next.name,
      groupType: groupTypeLabel,
      now: matchedNodes[0]?.name ?? null,
      nodes: matchedNodes.map((n) => ({ ...n })),
    };
    const liveIdx = previewProxies.groups.findIndex(
      (g) => g.name === (oldName ?? next.name)
    );
    if (liveIdx >= 0) previewProxies.groups[liveIdx] = liveGroup;
    else previewProxies.groups.push(liveGroup);

    return structuredClone(previewState);
  },
  async deleteProxyGroup(id: string): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("delete_proxy_group", { id });
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>(
        `/api/proxy-groups/${encodeURIComponent(id)}`,
        { method: "DELETE" }
      );
    }
    const removed = previewState.config.proxyGroups.find((g) => g.id === id);
    previewState.config.proxyGroups = previewState.config.proxyGroups.filter(
      (g) => g.id !== id
    );
    if (removed) {
      previewProxies.groups = previewProxies.groups.filter(
        (g) => g.name !== removed.name
      );
    }
    return structuredClone(previewState);
  },
  async reorderProxyGroups(ids: string[]): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("reorder_proxy_groups", { ids });
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>("/api/proxy-groups/reorder", {
        method: "POST",
        body: JSON.stringify({ ids }),
      });
    }
    const map = new Map(previewState.config.proxyGroups.map((g) => [g.id, g]));
    const next: CustomProxyGroup[] = [];
    for (const id of ids) {
      const found = map.get(id);
      if (found) {
        next.push(found);
        map.delete(id);
      }
    }
    for (const rest of map.values()) next.push(rest);
    previewState.config.proxyGroups = next;
    const orderNames = next.map((g) => g.name);
    previewProxies.groups.sort((a, b) => {
      const ia = orderNames.indexOf(a.name);
      const ib = orderNames.indexOf(b.name);
      return (ia === -1 ? 999 : ia) - (ib === -1 ? 999 : ib);
    });
    return structuredClone(previewState);
  },
  async reorderSingleSubGroups(
    subId: string,
    names: string[]
  ): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("reorder_single_sub_groups", { subId, names });
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>("/api/proxy-groups/reorder-single", {
        method: "POST",
        body: JSON.stringify({ subId, names }),
      });
    }
    previewState.config.settings.singleSubGroupOrders = {
      ...(previewState.config.settings.singleSubGroupOrders || {}),
      [subId]: names,
    };
    previewProxies.groups.sort((a, b) => {
      const ia = names.indexOf(a.name);
      const ib = names.indexOf(b.name);
      return (ia === -1 ? 999 : ia) - (ib === -1 ? 999 : ib);
    });
    return structuredClone(previewState);
  },
  async applyBuiltinRuleset(): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("apply_builtin_ruleset");
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>("/api/rules/apply-builtin", {
        method: "POST",
      });
    }
    return structuredClone(previewState);
  },
  async getRuleProviders(): Promise<RuleProviderItem[]> {
    if (isTauri()) return invoke("get_rule_providers");
    if (isOpenWrt()) return owrtFetch<RuleProviderItem[]>("/api/rule-providers");
    return structuredClone(previewRuleProviders);
  },
  async updateRuleProvider(name: string): Promise<RuleProviderItem[]> {
    if (isTauri()) return invoke("update_rule_provider", { name });
    if (isOpenWrt()) {
      return owrtFetch<RuleProviderItem[]>(
        `/api/rule-providers/${encodeURIComponent(name)}/update`,
        { method: "POST" }
      );
    }
    const target = previewRuleProviders.find((p) => p.name === name);
    if (target) target.updatedAt = "刚刚";
    return structuredClone(previewRuleProviders);
  },
  async queryRulesetEntries(
    name: string,
    query = "",
    offset = 0,
    limit = 100
  ): Promise<RuleSetEntriesPage> {
    if (isTauri()) {
      return invoke("query_ruleset_entries", { name, query, offset, limit });
    }
    if (isOpenWrt()) {
      throw new Error("OpenWrt 端为节省路由器内存，不提供内置规则集明细解码");
    }
    const meta = previewRuleProviders.find((p) => p.name === name);
    const behavior = meta?.behavior || "domain";
    const pool = PREVIEW_RULESET_SAMPLES[name] ?? [
      `+.${name}.com`,
      `api.${name}.com`,
      `cdn.${name}.net`,
    ];
    const q = query.trim().toLowerCase();
    const matched = q
      ? pool.filter((e) => e.toLowerCase().includes(q) || q.includes(e.replace(/^\+\./, "").toLowerCase()))
      : pool;
    return {
      name,
      behavior,
      totalCount: meta?.ruleCount ?? pool.length,
      matchedCount: matched.length,
      offset,
      limit,
      entries: matched.slice(offset, offset + limit),
      source: meta?.updatedAt ? "runtime" : "embedded",
      updatedAt: meta?.updatedAt ?? null,
    };
  },
  async searchAllRulesets(
    query: string,
    limitPerSet = 5
  ): Promise<RuleSetGlobalMatch[]> {
    if (isTauri()) {
      return invoke("search_all_rulesets", { query, limitPerSet });
    }
    if (isOpenWrt()) {
      return [];
    }
    const q = query.trim().toLowerCase();
    if (!q) return [];
    const results: RuleSetGlobalMatch[] = [];
    for (const p of previewRuleProviders) {
      const pool = PREVIEW_RULESET_SAMPLES[p.name] ?? [];
      const hits = pool.filter(
        (e) =>
          e.toLowerCase().includes(q) ||
          (p.behavior === "domain" &&
            q.endsWith(e.replace(/^\+\./, "").toLowerCase())) ||
          (p.behavior === "ipcidr" && q.startsWith(e.split(".")[0] + "."))
      );
      if (hits.length > 0) {
        const bound = previewState.config.rules.find(
          (r) => r.ruleType === "RULE-SET" && r.payload === p.name
        );
        results.push({
          name: p.name,
          behavior: p.behavior,
          totalCount: p.ruleCount,
          matchedCount: hits.length,
          sampleEntries: hits.slice(0, limitPerSet),
          action: bound?.action ?? null,
          enabled: bound?.enabled ?? false,
        });
      }
    }
    return results;
  },
  async saveRule(rule: CustomRule): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("save_rule", { rule });
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>("/api/rules/save", {
        method: "POST",
        body: JSON.stringify(rule),
      });
    }
    const id = rule.id || `rule-${Date.now().toString(36)}`;
    const next = { ...rule, id };
    const idx = previewState.config.rules.findIndex((r) => r.id === id);
    if (idx >= 0) previewState.config.rules[idx] = next;
    else previewState.config.rules.unshift(next);
    return structuredClone(previewState);
  },
  async toggleRule(id: string, enabled: boolean): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("toggle_rule", { id, enabled });
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>(
        `/api/rules/${encodeURIComponent(id)}/toggle`,
        {
          method: "POST",
          body: JSON.stringify({ enabled }),
        }
      );
    }
    const r = previewState.config.rules.find((x) => x.id === id);
    if (r) r.enabled = enabled;
    return structuredClone(previewState);
  },
  async deleteRule(id: string): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("delete_rule", { id });
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>(
        `/api/rules/${encodeURIComponent(id)}`,
        { method: "DELETE" }
      );
    }
    previewState.config.rules = previewState.config.rules.filter((x) => x.id !== id);
    return structuredClone(previewState);
  },
  async getLanDevices(): Promise<LanDeviceItem[]> {
    if (isOpenWrt()) {
      return owrtFetch<LanDeviceItem[]>("/api/lan-devices");
    }
    const policies = previewState.config.devicePolicies ?? [];
    const base: LanDeviceItem[] = [
      {
        ip: "192.168.1.50",
        mac: "aa:bb:cc:11:22:50",
        hostname: "Apple-TV",
        remark: "客厅电视",
        online: true,
        activeConnections: 6,
        downloadBytes: 42_500_000,
        uploadBytes: 1_800_000,
        policyId: null,
        action: "FOLLOW",
        enabled: false,
        manual: false,
      },
      {
        ip: "192.168.1.60",
        mac: "aa:bb:cc:11:22:60",
        hostname: "Synology-NAS",
        remark: "群晖 NAS",
        online: true,
        activeConnections: 14,
        downloadBytes: 512_000_000,
        uploadBytes: 128_000_000,
        policyId: null,
        action: "FOLLOW",
        enabled: false,
        manual: false,
      },
    ];
    for (const dev of base) {
      const p = policies.find((x) => x.ip === dev.ip);
      if (p) {
        dev.policyId = p.id;
        dev.remark = p.name || dev.remark;
        dev.action = p.enabled ? p.action : "FOLLOW";
        dev.enabled = p.enabled;
      }
    }
    for (const p of policies) {
      if (!base.some((d) => d.ip === p.ip)) {
        base.push({
          ip: p.ip,
          mac: p.mac,
          hostname: "",
          remark: p.name,
          online: false,
          activeConnections: 0,
          downloadBytes: 0,
          uploadBytes: 0,
          policyId: p.id,
          action: p.enabled ? p.action : "FOLLOW",
          enabled: p.enabled,
          manual: true,
        });
      }
    }
    return base;
  },
  async saveDevicePolicy(policy: DevicePolicy): Promise<AppStateSnapshot> {
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>("/api/device-policies", {
        method: "POST",
        body: JSON.stringify(policy),
      });
    }
    const list = [...(previewState.config.devicePolicies ?? [])];
    const isFollow = !policy.action || policy.action === "FOLLOW";
    const idx = list.findIndex((x) => (policy.id && x.id === policy.id) || x.ip === policy.ip);
    if (isFollow && !policy.name.trim()) {
      if (idx >= 0) list.splice(idx, 1);
    } else if (idx >= 0) {
      list[idx] = { ...policy, id: list[idx].id, enabled: !isFollow };
    } else {
      list.unshift({
        ...policy,
        id: policy.id || `dev-${Date.now().toString(36)}`,
        enabled: !isFollow,
      });
    }
    previewState.config.devicePolicies = list;
    return structuredClone(previewState);
  },
  async deleteDevicePolicy(id: string): Promise<AppStateSnapshot> {
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>(
        `/api/device-policies/${encodeURIComponent(id)}`,
        { method: "DELETE" }
      );
    }
    previewState.config.devicePolicies = (previewState.config.devicePolicies ?? []).filter(
      (x) => x.id !== id
    );
    return structuredClone(previewState);
  },
  async getProxies(): Promise<ProxiesOverview> {
    if (isTauri()) return invoke("get_proxies");
    if (isOpenWrt()) return owrtFetch<ProxiesOverview>("/api/proxies");
    const cloned = structuredClone(previewProxies);
    if (!cloned.allNodes || cloned.allNodes.length === 0) {
      const seen = new Set<string>();
      const list = [];
      for (const n of cloned.groups[0]?.nodes ?? []) {
        if (
          n.nodeType !== "URLTest" &&
          n.nodeType !== "Fallback" &&
          n.nodeType !== "Direct" &&
          n.nodeType !== "Selector" &&
          !seen.has(n.name)
        ) {
          seen.add(n.name);
          list.push(n);
        }
      }
      cloned.allNodes = list;
    }
    return cloned;
  },
  async selectProxy(group: string, name: string): Promise<void> {
    if (isTauri()) return invoke("select_proxy", { group, name });
    if (isOpenWrt()) {
      await owrtFetch("/api/proxies/select", {
        method: "POST",
        body: JSON.stringify({ group, name }),
      });
      return;
    }
    const g = previewProxies.groups.find((x) => x.name === group);
    if (g) g.now = name;
  },
  async testGroupDelay(group: string): Promise<Record<string, number>> {
    if (isTauri()) return invoke("test_group_delay", { group });
    if (isOpenWrt()) {
      return owrtFetch<Record<string, number>>("/api/proxies/test-group", {
        method: "POST",
        body: JSON.stringify({ group }),
      });
    }
    const out: Record<string, number> = {};
    const g = previewProxies.groups.find((x) => x.name === group);
    g?.nodes.forEach((n) => {
      if (n.nodeType !== "Direct") {
        const d = Math.floor(20 + Math.random() * 115);
        n.delay = d;
        out[n.name] = d;
      }
    });
    return out;
  },
  async testProxyDelay(name: string): Promise<number | null> {
    if (isTauri()) return invoke("test_proxy_delay", { name });
    if (isOpenWrt()) {
      return owrtFetch<number | null>("/api/proxies/test-node", {
        method: "POST",
        body: JSON.stringify({ name }),
      });
    }
    const waitMs = 120 + Math.floor(Math.random() * 580);
    await new Promise((resolve) => window.setTimeout(resolve, waitMs));
    const d = Math.random() < 0.08 ? null : Math.floor(22 + Math.random() * 145);
    for (const g of previewProxies.groups) {
      for (const n of g.nodes) {
        if (n.name === name) {
          n.delay = d;
          n.alive = d !== null;
        }
      }
    }
    for (const n of previewProxies.allNodes ?? []) {
      if (n.name === name) {
        n.delay = d;
        n.alive = d !== null;
      }
    }
    const hist = seedPreviewDelayHistory(name);
    hist.push({ at: Math.floor(Date.now() / 1000), ms: d ?? 0 });
    if (hist.length > 24) hist.shift();
    return d;
  },
  async getTraffic(): Promise<TrafficSnapshot> {
    if (isTauri()) return invoke("get_traffic");
    if (isOpenWrt()) return owrtFetch<TrafficSnapshot>("/api/traffic");
    return {
      up: Math.floor(220_000 + Math.random() * 1_400_000),
      down: Math.floor(3_400_000 + Math.random() * 12_000_000),
    };
  },
  async getTrafficStats(days = 7, end?: string): Promise<TrafficStatsSnapshot> {
    if (isTauri()) return invoke("get_traffic_stats", { days, end });
    if (isOpenWrt()) {
      return owrtFetch<TrafficStatsSnapshot>(`/api/traffic-stats?days=${encodeURIComponent(days)}${end ? "&end=" + encodeURIComponent(end) : ""}`);
    }
    const clamped = Math.max(1, Math.min(90, days));
    const now = end ? new Date(end + "T12:00:00") : new Date();
    const daily = Array.from({ length: clamped }, (_, idx) => {
      const d = new Date(now);
      d.setDate(now.getDate() - (clamped - 1 - idx));
      const date = formatLocalYmd(d);
      if (previewTrafficCleared) {
        return { date, upload: 0, download: 0, connections: 0 };
      }
      const seed = (idx + 1) * 1.37;
      const download = Math.floor((420 + (Math.sin(seed) + 1) * 680) * 1024 * 1024);
      const upload = Math.floor(download * 0.14);
      return { date, upload, download, connections: 180 + idx * 17 };
    });
    const totalDownload = daily.reduce((a, b) => a + b.download, 0);
    const totalUpload = daily.reduce((a, b) => a + b.upload, 0);
    const totalConnections = daily.reduce((a, b) => a + b.connections, 0);
    const totalBytes = totalDownload + totalUpload;
    const directBytes = previewTrafficCleared ? 0 : Math.round(totalBytes * 0.24);
    const proxyBytes = previewTrafficCleared ? 0 : Math.max(0, totalBytes - directBytes);
    const last = daily[daily.length - 1];
    const hourly = clamped === 1
      ? Array.from({ length: 24 }, (_, hour) => {
          const label = `${String(hour).padStart(2, "0")}:00`;
          if (previewTrafficCleared) {
            return { date: label, upload: 0, download: 0, connections: 0 };
          }
          const wave = Math.max(0.08, Math.sin(((hour - 7) / 24) * Math.PI * 2) * 0.55 + 0.55);
          const download = Math.round(((last?.download ?? 600_000_000) / 14) * wave);
          const upload = Math.round(download * 0.14);
          return { date: label, upload, download, connections: Math.max(4, Math.round(wave * 24)) };
        })
      : undefined;
    return {
      days: clamped,
      totalUpload,
      totalDownload,
      totalConnections,
      todayUpload: last?.upload ?? 0,
      todayDownload: last?.download ?? 0,
      daily,
      hourly,
      directBytes,
      proxyBytes,
      topApps: previewTrafficCleared
        ? []
        : [
            { name: "chrome", upload: 260_000_000, download: 2_850_000_000, connections: 412 },
            { name: "Code", upload: 180_000_000, download: 1_120_000_000, connections: 225 },
            { name: "curl", upload: 42_000_000, download: 390_000_000, connections: 96 },
            { name: "Telegram", upload: 55_000_000, download: 280_000_000, connections: 64 },
          ],
      topNodes: previewTrafficCleared
        ? []
        : [
            { name: "[主订阅 Sub_01] 🇯🇵 JP-01 东京高速", upload: 310_000_000, download: 2_640_000_000, connections: 380 },
            { name: "[主订阅 Sub_01] 🇭🇰 HK-02 香港 CN2", upload: 120_000_000, download: 1_240_000_000, connections: 210 },
            { name: "DIRECT", upload: 95_000_000, download: 760_000_000, connections: 295 },
            { name: "[备用机场 Backup_HK] 🇺🇸 US-01 洛杉矶 CN2", upload: 48_000_000, download: 340_000_000, connections: 88 },
          ],
      topDomains: previewTrafficCleared
        ? []
        : [
            { name: "github.com", upload: 148_000_000, download: 1_620_000_000, connections: 284 },
            { name: "api.openai.com", upload: 92_000_000, download: 980_000_000, connections: 196 },
            { name: "www.youtube.com", upload: 34_000_000, download: 1_240_000_000, connections: 142 },
            { name: "cdn.jsdelivr.net", upload: 18_000_000, download: 460_000_000, connections: 118 },
          ],
      isOpenwrt: false,
      updatedAt: now.toISOString(),
    };
  },
  async clearTrafficStats(): Promise<void> {
    if (isTauri()) return invoke("clear_traffic_stats");
    if (isOpenWrt()) {
      await owrtFetch("/api/traffic-stats", { method: "DELETE" });
      return;
    }
    previewTrafficCleared = true;
  },
  async getConnections(): Promise<ConnectionsSnapshot> {
    if (isTauri()) return invoke("get_connections");
    if (isOpenWrt()) return owrtFetch<ConnectionsSnapshot>("/api/connections");
    previewConnections.downloadTotal += Math.floor(140_000 + Math.random() * 480_000);
    previewConnections.uploadTotal += Math.floor(18_000 + Math.random() * 64_000);
    return structuredClone(previewConnections);
  },
  async getAppIcon(key: string): Promise<string | null> {
    if (isTauri()) return invoke("get_app_icon", { key });
    if (isOpenWrt()) return null;
    return getPreviewAppIcon(key);
  },

  async getSystemProcesses(): Promise<SystemAppProcess[]> {
    if (isTauri()) return invoke("get_system_processes");
    if (isOpenWrt()) return [];
    return structuredClone(previewSystemProcesses);
  },
  async closeConnection(id: string): Promise<void> {
    if (isTauri()) return invoke("close_connection", { id });
    if (isOpenWrt()) {
      await owrtFetch(`/api/connections/${encodeURIComponent(id)}`, {
        method: "DELETE",
      });
      return;
    }
    previewConnections.connections = previewConnections.connections.filter(
      (c) => c.id !== id
    );
  },
  async closeAllConnections(): Promise<void> {
    if (isTauri()) return invoke("close_all_connections");
    if (isOpenWrt()) {
      await owrtFetch("/api/connections", { method: "DELETE" });
      return;
    }
    previewConnections.connections = [];
  },
  async getLogs(): Promise<LogEntry[]> {
    if (isTauri()) return invoke("get_logs");
    if (isOpenWrt()) return owrtFetch<LogEntry[]>("/api/logs");
    return structuredClone(previewLogs);
  },
  async clearLogs(): Promise<void> {
    if (isTauri()) return invoke("clear_logs");
    if (isOpenWrt()) {
      await owrtFetch("/api/logs", { method: "DELETE" });
      return;
    }
    previewLogs = [];
  },
  async getRouterLogs(scope: "mio" | "all" = "mio"): Promise<RouterDiagnosticsLog> {
    if (isOpenWrt()) {
      return owrtFetch<RouterDiagnosticsLog>(
        `/api/router-logs?scope=${encodeURIComponent(scope)}`
      );
    }
    return {
      systemLogs: [
        {
          time: "13:25:05",
          level: "info",
          message: "daemon.info kaze-openwrt: Mio OpenWrt Web UI listening on http://0.0.0.0:9098",
        },
        {
          time: "13:25:06",
          level: "info",
          message: "OpenWrt 透明代理已启用：fw4 放行 kaze-tun 转发 + 局域网 DNS 53→:1053",
        },
      ],
      memTotalKb: 1048576,
      memAvailableKb: 642048,
      swapTotalKb: 332796,
      swapFreeKb: 320000,
      tunIfaceUp: true,
      fw4RulesInstalled: true,
      dnsPort: 1053,
      conflicts: [],
      conflictHint: null,
    };
  },
  async getGeneratedYaml(): Promise<string> {
    if (isTauri()) return invoke("get_generated_yaml");
    if (isOpenWrt()) {
      const res = await owrtFetch<{ yaml: string }>("/api/generated-yaml");
      return res.yaml;
    }
    return SAMPLE_YAML;
  },
  async checkAppUpdate(): Promise<AppUpdateInfo> {
    if (isTauri()) return invoke("check_app_update");
    if (isOpenWrt()) return owrtFetch<AppUpdateInfo>("/api/updates/app");
    return {
      currentVersion: "1.2.6",
      latestVersion: "1.2.6",
      hasUpdate: false,
      releaseName: "Mio v1.2.6",
      releaseNotes: [
        "### Mio v1.2.6 Final 兜底策略组、端口冲突与单实例保护、隐私泄露检测、自定义节点过滤与前端懒加载分包",
        "- **独立 `Final 兜底` 分组与高倍率节点自动避让**：新增受保护的 `Final 兜底`（`MATCH 兜底`）策略组解耦主代理与兜底规则，补充 NVIDIA / AMD / Intel 国内驱动镜像直连规则；支持自动测速/容灾池自动避让高倍率节点，并开放自定义排除与强制保留关键词及「已自动过滤节点」一键救回。",
        "- **端口冲突检测、桌面单实例保护与 Windows 环境体检**：启动/热重载自动校验混合端口监听状态并跨平台识别占用进程（冲突阻塞时跳过写入坏系统代理）；接入桌面单实例锁并完善 Windows UAC 提权平稳交接与 `KAZE_DATA_DIR` 隔离兼容；新增 Windows 缺失 `hosts` 与残余物理网卡 IPv4 Forwarding 体检与幂等修复命令。",
        "- **DNS / IPv6 / WebRTC 隐私泄露检测与前端懒加载提速**：规则页与桌面 MCP 新增一键隐私泄露检测（TUN 模式下经 `__MioProbe` 隔离通道精准比对直连与代理出口，连接页大流量告警支持一键改直连）；全站按路由/弹窗拆分为独立懒加载分包并补齐 `ChunkErrorBoundary` 错边界，主包体积减半。",
      ].join("\n"),
      publishedAt: new Date().toISOString(),
      htmlUrl: "https://github.com/zhiyang66/mio/releases",
      assetName: "Mio_1.2.6_amd64.deb",
      assetSize: 26_800_000,
      downloadUrl:
        "https://github.com/zhiyang66/mio/releases/download/v1.2.6/Mio_1.2.6_amd64.deb",
      repoUrl: "https://github.com/zhiyang66/mio",
      message: "当前已是最新版本 v1.2.6",
    };
  },
  async downloadAppUpdate(
    downloadUrl: string,
    assetName: string
  ): Promise<DownloadedUpdateResult> {
    if (isTauri()) return invoke("download_app_update", { downloadUrl, assetName });
    if (isOpenWrt()) {
      window.open(downloadUrl, "_blank", "noopener,noreferrer");
      return { filePath: assetName, sizeBytes: 0 };
    }
    await new Promise((r) => window.setTimeout(r, 600));
    return { filePath: `~/.config/kaze/updates/${assetName}`, sizeBytes: 26_800_000 };
  },
  async installAppUpdate(filePath: string): Promise<string> {
    if (isTauri()) return invoke("install_app_update", { filePath });
    await new Promise((r) => window.setTimeout(r, 600));
    return `预览模式模拟自动安装：${filePath}`;
  },
  async checkCoreUpdate(): Promise<CoreUpdateInfo> {
    if (isTauri()) return invoke("check_core_update");
    if (isOpenWrt()) return owrtFetch<CoreUpdateInfo>("/api/updates/core");
    return {
      currentVersion: "v1.19.34",
      latestVersion: "v1.19.34",
      hasUpdate: false,
      publishedAt: new Date().toISOString(),
      htmlUrl: "https://github.com/MetaCubeX/mihomo/releases/latest",
      assetName: "mihomo-linux-amd64-v2-v1.19.34.gz",
      assetSize: 16_800_000,
      downloadUrl: "https://github.com/MetaCubeX/mihomo/releases/latest",
      target: "linux-amd64",
      message: "当前 Mihomo 内核 v1.19.34 已是最新版本",
    };
  },
  async upgradeMihomoCore(): Promise<CoreUpgradeResult> {
    if (isTauri()) return invoke("upgrade_mihomo_core");
    if (isOpenWrt()) {
      return owrtFetch<CoreUpgradeResult>("/api/updates/core/upgrade", {
        method: "POST",
      });
    }
    await new Promise((r) => window.setTimeout(r, 900));
    return {
      snapshot: structuredClone(previewState),
      newVersion: previewState.core.version || "v1.19.34",
      tunNeedsRegrant: false,
    };
  },
  async openExternalUrl(url: string): Promise<void> {
    if (isTauri()) return invoke("open_external_url", { url });
    window.open(url, "_blank", "noopener,noreferrer");
  },
  async openDownloadedFolder(filePath: string): Promise<void> {
    if (isTauri()) return invoke("open_downloaded_folder", { filePath });
  },

  // ---------- Feature 3: OpenWrt One-Click Self Upgrade ----------
  async installOpenWrtAppUpdate(
    targetVersion: string,
    downloadUrl?: string | null
  ): Promise<OpenWrtUpgradeResult> {
    if (isOpenWrt()) {
      return owrtFetch<OpenWrtUpgradeResult>("/api/updates/app/install", {
        method: "POST",
        body: JSON.stringify({ targetVersion, downloadUrl: downloadUrl ?? null }),
      });
    }
    await new Promise((r) => window.setTimeout(r, 800));
    return {
      ok: true,
      targetVersion: targetVersion.startsWith("v") ? targetVersion : `v${targetVersion}`,
      arch: "x86_64",
      sha256Verified: true,
      message: `预览模式模拟：已校验并升级至 ${targetVersion}`,
    };
  },

  // ---------- Feature 4: Custom & Chained Nodes ----------
  async parseNodeUris(rawInput: string): Promise<ParsedNodePreview[]> {
    if (isTauri()) return invoke("parse_node_uris", { input: rawInput });
    if (isOpenWrt()) {
      return owrtFetch<ParsedNodePreview[]>("/api/custom-nodes/parse", {
        method: "POST",
        body: JSON.stringify({ input: rawInput }),
      });
    }
    return rawInput
      .split(/\r?\n/)
      .map((l) => l.trim())
      .filter((l) => l && !l.startsWith("#"))
      .map((line) => {
        const m4 = line.match(/^([^:\s]+):(\d+):([^:\s]+):(.+)$/);
        if (m4) {
          return {
            ok: true,
            rawLine: line,
            name: `SOCKS5 (${m4[1]}:${m4[2]})`,
            protocol: "socks5",
            server: m4[1],
            port: Number(m4[2]),
            normalizedUri: `socks5://${encodeURIComponent(m4[3])}:${encodeURIComponent(m4[4])}@${m4[1]}:${m4[2]}`,
            summary: "SOCKS5 住宅/认证代理",
          };
        }
        const protoMatch = line.match(/^(vless|vmess|trojan|ss|hysteria2|hy2|socks5|socks|http|https):\/\//i);
        if (!protoMatch) {
          return {
            ok: false,
            rawLine: line,
            name: "",
            protocol: "",
            server: "",
            port: 0,
            normalizedUri: "",
            summary: "",
            error: "无法识别节点格式，支持 vless/vmess/trojan/ss/hy2/socks5/http 或 IP:端口:账号:密码",
          };
        }
        const rawProto = protoMatch[1].toLowerCase();
        const proto = rawProto === "hy2" ? "hysteria2" : rawProto === "socks" ? "socks5" : rawProto;
        const fragIdx = line.indexOf("#");
        const frag = fragIdx >= 0 ? decodeURIComponent(line.slice(fragIdx + 1)) : "";
        const hostMatch = line.match(/@([^/:?#]+):(\d+)/);
        const server = hostMatch ? hostMatch[1] : "example.com";
        const port = hostMatch ? Number(hostMatch[2]) : 443;
        return {
          ok: true,
          rawLine: line,
          name: frag || `${proto.toUpperCase()} (${server}:${port})`,
          protocol: proto,
          server,
          port,
          normalizedUri: line,
          summary: `${proto.toUpperCase()} 节点`,
        };
      });
  },
  async saveCustomNode(
    node: CustomNode,
    selectAfterSave = false
  ): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("save_custom_node", { node, selectAfterSave });
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>("/api/custom-nodes", {
        method: "POST",
        body: JSON.stringify({ node, selectAfterSave }),
      });
    }
    const list = previewState.config.customNodes || [];
    const nextNode: CustomNode = {
      ...node,
      id: node.id || `cn-${Date.now().toString(36)}`,
    };
    const idx = list.findIndex((x) => x.id === nextNode.id);
    if (idx >= 0) list[idx] = nextNode;
    else list.push(nextNode);
    previewState.config.customNodes = list;
    return structuredClone(previewState);
  },
  async toggleCustomNode(id: string, enabled: boolean): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("toggle_custom_node", { id, enabled });
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>(
        `/api/custom-nodes/${encodeURIComponent(id)}/toggle`,
        { method: "POST", body: JSON.stringify({ enabled }) }
      );
    }
    const item = (previewState.config.customNodes || []).find((x) => x.id === id);
    if (item) item.enabled = enabled;
    return structuredClone(previewState);
  },
  async deleteCustomNode(id: string): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("delete_custom_node", { id });
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>(
        `/api/custom-nodes/${encodeURIComponent(id)}`,
        { method: "DELETE" }
      );
    }
    previewState.config.customNodes = (previewState.config.customNodes || []).filter(
      (x) => x.id !== id
    );
    return structuredClone(previewState);
  },

  // ---------- Feature 1: Route Simulation & Single-Node Exit / Unlock Probe ----------
  async testRoute(req: RouteTestRequest): Promise<RouteTestResult> {
    if (isTauri()) return invoke("test_route", { req });
    if (isOpenWrt()) {
      return owrtFetch<RouteTestResult>("/api/diagnostics/route-test", {
        method: "POST",
        body: JSON.stringify(req),
      });
    }
    const clean = req.target
      .trim()
      .replace(/^https?:\/\//i, "")
      .split(/[/?#]/)[0]
      .replace(/:\d+$/, "")
      .toLowerCase();
    const isAi = /(openai|chatgpt|claude|anthropic|gemini|google|antigravity)/.test(clean);
    const isCn = /(baidu|qq|weixin|bilibili|taobao|jd|zhihu|\.cn$)/.test(clean);
    const action = isAi ? "AI 服务" : isCn ? "DIRECT" : "Final 兜底";
    return {
      normalizedTarget: clean || "example.com",
      targetKind: /^\d+\.\d+\.\d+\.\d+$/.test(clean) ? "ipv4" : "domain",
      proxyMode: previewState.config.settings.mode,
      matchedStage: isAi || isCn ? "builtin" : "fallback",
      matchedStageLabel: isAi || isCn ? "③ 内置场景规则" : "④ 兜底策略",
      matchedRuleType: isAi || isCn ? "RULE-SET" : "MATCH",
      matchedPayload: isAi ? "ai-intl" : isCn ? "geosite-cn" : "*",
      matchedRuleset: isAi ? "ai-intl" : isCn ? "geosite-cn" : null,
      matchedEntry: isAi ? `+.${clean}` : isCn ? `+.${clean}` : null,
      matchedComment: isAi ? "海外 AI 服务走专属纯净线路" : isCn ? "中国大陆域名直连" : "未命中前置规则，由默认兜底策略处理",
      action,
      resolvedChain:
        action === "DIRECT"
          ? ["DIRECT"]
          : isAi
            ? ["AI 服务", "🇺🇸 美国住宅落地 · 链式"]
            : ["Final 兜底", "Proxy 节点选择", "Auto 自动测速", "🇭🇰 HK-01 香港高速"],
      finalNode:
        action === "DIRECT"
          ? "DIRECT"
          : isAi
            ? "🇺🇸 美国住宅落地 · 链式"
            : "🇭🇰 HK-01 香港高速",
      finalDelay: action === "DIRECT" ? null : isAi ? 128 : 28,
      dialerProxy: isAi ? "🇭🇰 HK-01 香港高速" : null,
      notes: [],
    };
  },
  async nodeDetails(name: string): Promise<import("../types").NodeDetails> {
    if (isTauri()) return invoke("node_details", { name });
    if (isOpenWrt()) return owrtFetch("/api/proxies/details", {
      method: "POST", body: JSON.stringify({ name }),
    });
    const history = [...seedPreviewDelayHistory(name)];
    const bytes = previewTrafficCleared ? 0 : 420_000_000 + (name.length * 73_000_000) % 2_400_000_000;
    return { history, bytes };
  },

  async probeOutbound(node: string, specific = false): Promise<import("../types").OutboundResult> {
    if (isTauri()) return invoke("probe_outbound", { node, specific });
    if (isOpenWrt()) return owrtFetch("/api/diagnostics/outbound", {
      method: "POST", body: JSON.stringify({ nodeName: node, specific }),
    });
    await new Promise((r) => window.setTimeout(r, 320));
    const isDirect = node === "DIRECT" || (!specific && previewState.config.settings.mode === "direct");
    const isUs = !isDirect && /美国|US|🇺🇸/i.test(node);
    const isJp = !isDirect && /日本|JP|🇯🇵/i.test(node);
    const isHk = !isDirect && /香港|HK|🇭🇰/i.test(node);
    return {
      node: isDirect ? "DIRECT" : node,
      direct: isDirect,
      ip: isDirect ? "114.242.198.41" : isUs ? "23.160.192.42" : isJp ? "103.152.220.18" : "45.141.65.112",
      country: isDirect ? "中国" : isUs ? "美国" : isJp ? "日本" : isHk ? "中国香港" : "新加坡",
      region: isDirect ? "北京市" : isUs ? "California" : isJp ? "Tokyo" : "",
      city: isDirect ? "北京" : isUs ? "Los Angeles" : isJp ? "Tokyo" : isHk ? "Hong Kong" : "Singapore",
      isp: isDirect ? "China Unicom" : isUs ? "Comcast Cable" : isJp ? "KDDI Corporation" : "Cloudflare Asia",
      asn: isDirect ? "AS4808" : isUs ? "AS7922" : isJp ? "AS2516" : "AS45102",
      samples: isDirect ? [18, 20, 19] : isUs ? [142, 149, 145] : isJp ? [61, 65, 62] : [26, 29, 27],
      checkedAt: new Date().toISOString(),
    };
  },

  async probeNodeExit(nodeName: string): Promise<NodeExitProbeResult> {
    if (isTauri()) return invoke("probe_node_exit", { nodeName });
    if (isOpenWrt()) {
      return owrtFetch<NodeExitProbeResult>("/api/diagnostics/probe-node", {
        method: "POST",
        body: JSON.stringify({ nodeName }),
      });
    }
    await new Promise((r) => window.setTimeout(r, 650));
    const isUs = /美国|US|🇺🇸/i.test(nodeName);
    const isJp = /日本|JP|🇯🇵/i.test(nodeName);
    const isHk = /香港|HK|🇭🇰/i.test(nodeName);
    const matchedCustom = (previewState.config.customNodes || []).find(
      (n) => n.name === nodeName
    );
    return {
      nodeName,
      dialerProxy: matchedCustom?.dialerProxy ?? null,
      exitIp: isUs ? "23.160.192.42" : isJp ? "103.152.220.18" : "45.141.65.112",
      country: isUs ? "美国" : isJp ? "日本" : isHk ? "中国香港" : "新加坡",
      countryCode: isUs ? "US" : isJp ? "JP" : isHk ? "HK" : "SG",
      region: isUs ? "California" : isJp ? "Tokyo" : "",
      city: isUs ? "Los Angeles" : isJp ? "Tokyo" : isHk ? "Hong Kong" : "Singapore",
      asn: isUs ? "AS7922" : isJp ? "AS2516" : "AS45102",
      isp: isUs ? "Comcast Cable Communications" : isJp ? "KDDI Corporation" : "Cloudflare / Datacenter",
      ipType: isUs || isJp ? "residential" : "datacenter",
      latencyMs: isUs ? 132 : isJp ? 64 : 28,
      services: [
        { id: "openai", name: "OpenAI / ChatGPT", status: isHk ? "blocked" : "ok", detail: isHk ? "地区不支持" : "地区支持（API 可用）", latencyMs: 146 },
        { id: "claude", name: "Claude", status: isHk ? "blocked" : "ok", detail: isHk ? "当前地区不受支持" : "可正常访问", latencyMs: 162 },
        { id: "gemini", name: "Google / Gemini", status: isHk ? "blocked" : "ok", detail: isHk ? "地区暂不支持 Gemini" : "支持访问", latencyMs: 118 },
        { id: "youtube", name: "YouTube", status: "ok", detail: "完整可用", latencyMs: 84 },
        { id: "netflix", name: "Netflix", status: isUs || isJp ? "ok" : "partial", detail: isUs || isJp ? "完整解锁（含非自制剧）" : "仅解锁自制剧", latencyMs: 192 },
        { id: "disney", name: "Disney+", status: "ok", detail: "可正常访问", latencyMs: 155 },
      ],
      checkedAt: new Date().toTimeString().slice(0, 8),
    };
  },

  async runLeakTest(): Promise<LeakTestResult> {
    if (isTauri()) return invoke<LeakTestResult>("run_leak_test");
    if (isOpenWrt()) {
      throw new Error("OpenWrt 路由器模式暂不支持桌面端隐私泄露检测");
    }
    await new Promise((r) => window.setTimeout(r, 550));
    return {
      testedAt: Math.floor(Date.now() / 1000),
      proxyExitIp: "23.160.192.42",
      proxyExitCountry: "US",
      directExitIp: "114.242.198.41",
      directExitCountry: "CN",
      dnsServers: [{ ip: "172.68.146.12", country: "United States" }],
      dnsLeak: false,
      dnsNote: "预览模式示例：已通过模拟 TUN 路径探测递归 DNS 出口。",
      ipv6AddressDirect: null,
      ipv6AddressProxy: null,
      ipv6Leak: false,
      webrtcMappedIp: "23.160.192.42",
      webrtcLeak: false,
      webrtcNote: "预览模式示例：UDP STUN 映射地址与代理出口一致。",
      riskLevel: "safe",
      summary: "未发现明显的 DNS / IPv6 / WebRTC 泄露。",
    };
  },

  // ---------- Feature 2: Encrypted Backup & WebDAV Cross-Device Sync ----------
  async exportBackup(
    scopes: BackupScopes,
    passphrase?: string | null
  ): Promise<BackupExportResult> {
    if (isTauri()) {
      return invoke("export_backup", { scopes, passphrase: passphrase || null });
    }
    if (isOpenWrt()) {
      return owrtFetch<BackupExportResult>("/api/sync/export", {
        method: "POST",
        body: JSON.stringify({ scopes, passphrase: passphrase || null }),
      });
    }
    const content = JSON.stringify(
      {
        format: "mio-backup-v1",
        encrypted: Boolean(passphrase),
        exportedAt: new Date().toISOString().slice(0, 19).replace("T", " "),
        sourcePlatform: "preview-web",
        sourceAppVersion: "1.2.6",
        scopes,
        payload: {
          subscriptions: scopes.subscriptions ? previewState.config.subscriptions : undefined,
          manualRules: scopes.manualRules
            ? previewState.config.rules.filter((r) => !r.id.startsWith("builtin-"))
            : undefined,
          proxyGroups: scopes.proxyGroups ? previewState.config.proxyGroups : undefined,
          customNodes: scopes.customNodes ? previewState.config.customNodes || [] : undefined,
          devicePolicies: scopes.devicePolicies ? previewState.config.devicePolicies || [] : undefined,
        },
      },
      null,
      2
    );
    return {
      fileName: passphrase ? "mio-backup-preview-enc.json" : "mio-backup-preview.json",
      content,
      encrypted: Boolean(passphrase),
      sizeBytes: content.length,
    };
  },
  async inspectBackup(
    rawJson: string,
    passphrase?: string | null
  ): Promise<BackupInspectResult> {
    if (isTauri()) {
      return invoke("inspect_backup", { rawJson, passphrase: passphrase || null });
    }
    if (isOpenWrt()) {
      return owrtFetch<BackupInspectResult>("/api/sync/inspect", {
        method: "POST",
        body: JSON.stringify({ rawJson, passphrase: passphrase || null }),
      });
    }
    const parsed = JSON.parse(rawJson);
    const p = parsed.payload || {};
    return {
      format: parsed.format || "mio-backup-v1",
      encrypted: Boolean(parsed.encrypted),
      needsPassphrase: Boolean(parsed.encrypted && !passphrase),
      exportedAt: parsed.exportedAt || "刚刚",
      sourcePlatform: parsed.sourcePlatform || "linux-x86_64",
      sourceAppVersion: parsed.sourceAppVersion || "1.2.6",
      availableScopes: parsed.scopes || {
        subscriptions: true,
        manualRules: true,
        proxyGroups: true,
        customNodes: true,
        devicePolicies: true,
        includeLocalYaml: true,
        globalOverride: true,
      },
      subscriptions: { incoming: p.subscriptions?.length || 0, added: p.subscriptions?.length || 0, updated: 0, localOnly: previewState.config.subscriptions.length },
      manualRules: { incoming: p.manualRules?.length || 0, added: p.manualRules?.length || 0, updated: 0, localOnly: 0 },
      proxyGroups: { incoming: p.proxyGroups?.length || 0, added: 0, updated: p.proxyGroups?.length || 0, localOnly: 0 },
      customNodes: { incoming: p.customNodes?.length || 0, added: p.customNodes?.length || 0, updated: 0, localOnly: 0 },
      devicePolicies: { incoming: p.devicePolicies?.length || 0, added: p.devicePolicies?.length || 0, updated: 0, localOnly: 0 },
      localYamlCount: 0,
      hasGlobalOverride: Boolean(p.globalOverride),
      globalOverrideEnabled: Boolean(p.globalOverride?.enabled),
      globalOverrideLines: (p.globalOverride?.yaml || "")
        .split("\n")
        .filter((l: string) => l.trim().length > 0).length,
    };
  },
  async importBackup(
    rawJson: string,
    passphrase: string | null,
    mode: "merge" | "overwrite",
    scopes: BackupScopes
  ): Promise<AppStateSnapshot> {
    if (isTauri()) {
      return invoke("import_backup", { rawJson, passphrase, mode, scopes });
    }
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>("/api/sync/import", {
        method: "POST",
        body: JSON.stringify({ rawJson, passphrase, mode, scopes }),
      });
    }
    return structuredClone(previewState);
  },
  async saveWebDavConfig(webdav: WebDavSyncConfig): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("save_webdav_config", { webdav });
    if (isOpenWrt()) {
      return owrtFetch<AppStateSnapshot>("/api/sync/webdav", {
        method: "PUT",
        body: JSON.stringify(webdav),
      });
    }
    previewState.config.webdav = { ...webdav };
    return structuredClone(previewState);
  },
  async testWebDav(webdav: WebDavSyncConfig): Promise<WebDavTestResult> {
    if (isTauri()) return invoke("test_webdav", { webdav });
    if (isOpenWrt()) {
      return owrtFetch<WebDavTestResult>("/api/sync/webdav/test", {
        method: "POST",
        body: JSON.stringify(webdav),
      });
    }
    await new Promise((r) => window.setTimeout(r, 400));
    return {
      ok: Boolean(webdav.url.trim()),
      message: webdav.url.trim()
        ? "连接成功，检测到云端已有 Mio 同步文件（预览模式）"
        : "请先填写 WebDAV 地址",
      remoteExists: true,
      targetUrl: `${webdav.url.replace(/\/$/, "")}/${webdav.fileName || "mio-sync.json"}`,
    };
  },
  async pushWebDav(
    webdav: WebDavSyncConfig,
    scopes: BackupScopes,
    passphrase?: string | null
  ): Promise<WebDavSyncResult> {
    if (isTauri()) {
      return invoke("push_webdav", { webdav, scopes, passphrase: passphrase || null });
    }
    if (isOpenWrt()) {
      return owrtFetch<WebDavSyncResult>("/api/sync/webdav/push", {
        method: "POST",
        body: JSON.stringify({ webdav, scopes, passphrase: passphrase || null }),
      });
    }
    await new Promise((r) => window.setTimeout(r, 500));
    const syncedAt = new Date().toISOString().slice(0, 19).replace("T", " ");
    previewState.config.webdav = { ...webdav, lastSyncAt: syncedAt, lastSyncAction: "push" };
    return {
      ok: true,
      message: `已推送至云端（${passphrase ? "已加密" : "明文"}，预览模式）`,
      syncedAt,
    };
  },
  async pullWebDavInspect(
    webdav: WebDavSyncConfig,
    passphrase?: string | null
  ): Promise<WebDavSyncResult> {
    if (isTauri()) {
      return invoke("pull_webdav_inspect", { webdav, passphrase: passphrase || null });
    }
    if (isOpenWrt()) {
      return owrtFetch<WebDavSyncResult>("/api/sync/webdav/pull", {
        method: "POST",
        body: JSON.stringify({ webdav, passphrase: passphrase || null }),
      });
    }
    const exp = await api.exportBackup(
      {
        subscriptions: true,
        manualRules: true,
        proxyGroups: true,
        customNodes: true,
        devicePolicies: true,
        includeLocalYaml: true,
      },
      passphrase
    );
    const inspect = await api.inspectBackup(exp.content, passphrase);
    return {
      ok: true,
      message: "已拉取云端备份，请确认差异后应用（预览模式）",
      syncedAt: new Date().toISOString().slice(0, 19).replace("T", " "),
      inspect,
      rawContent: exp.content,
    };
  },

  // ---------- Global YAML Override, Desktop Local API & AI Guide ----------
  async getGlobalOverride(): Promise<GlobalOverrideConfig> {
    if (isTauri()) return invoke("get_global_override");
    if (isOpenWrt()) return owrtFetch<GlobalOverrideConfig>("/api/override");
    return structuredClone(
      previewState.config.globalOverride ?? { enabled: false, yaml: "" }
    );
  },
  async validateGlobalOverride(
    yaml: string,
    enabled: boolean
  ): Promise<GlobalOverrideValidationResult> {
    if (isTauri()) return invoke("validate_global_override", { yaml, enabled });
    if (isOpenWrt()) {
      return owrtFetch<GlobalOverrideValidationResult>("/api/override/validate", {
        method: "POST",
        body: JSON.stringify({ yaml, enabled }),
      });
    }
    const trimmed = yaml.trim();
    if (!trimmed) {
      return {
        valid: true,
        coreChecked: false,
        message: "覆写内容为空（将按 Mio 默认配置生效）",
        warnings: [],
        appliedKeys: [],
      };
    }
    if (/^\s*-\s+/.test(trimmed)) {
      return {
        valid: false,
        coreChecked: false,
        message: "YAML 语法或结构不合法",
        warnings: [],
        appliedKeys: [],
        errorDetail: "全局覆写 YAML 根节点必须是键值对映射（Mapping），不能是纯数组",
      };
    }
    const keys = Array.from(
      new Set(
        trimmed
          .split("\n")
          .map((l) => l.match(/^([a-zA-Z0-9_-]+)\s*:/)?.[1])
          .filter((k): k is string => Boolean(k))
      )
    );
    const warnings: string[] = [];
    if (keys.includes("external-controller") || keys.includes("secret")) {
      warnings.push("已忽略受保护控制字段 external-controller / secret（由 Mio 托管）");
    }
    return {
      valid: true,
      coreChecked: true,
      message: `Mihomo 内核预检 (mihomo -t) 通过，生效 ${keys.length} 个覆写字段（预览模式）`,
      warnings,
      appliedKeys: keys.filter((k) => k !== "external-controller" && k !== "secret"),
    };
  },
  async saveGlobalOverride(
    yaml: string,
    enabled: boolean
  ): Promise<SaveGlobalOverrideResponse> {
    if (isTauri()) return invoke("save_global_override", { yaml, enabled });
    if (isOpenWrt()) {
      return owrtFetch<SaveGlobalOverrideResponse>("/api/override", {
        method: "PUT",
        body: JSON.stringify({ yaml, enabled }),
      });
    }
    const validation = await api.validateGlobalOverride(yaml, enabled);
    if (!validation.valid) {
      throw new Error(validation.errorDetail || validation.message);
    }
    previewState.config.globalOverride = { enabled, yaml };
    return { validation, state: structuredClone(previewState) };
  },
  async getLocalApiStatus(): Promise<LocalApiStatus> {
    if (isTauri()) return invoke("get_local_api_status");
    const s = previewState.config.settings;
    const port = s.localApiPort ?? 19198;
    const allowLan = Boolean(s.localApiAllowLan);
    const enabled = Boolean(s.localApiEnabled);
    return {
      enabled,
      running: enabled,
      bindAddr: `${allowLan ? "0.0.0.0" : "127.0.0.1"}:${port}`,
      port,
      allowLan,
      lastError: null,
    };
  },
  async regenerateLocalApiToken(): Promise<AppStateSnapshot> {
    if (isTauri()) return invoke("regenerate_local_api_token");
    const rand = Math.random().toString(16).slice(2) + Date.now().toString(16);
    previewState.config.settings.localApiToken = `mio-${rand.slice(0, 24)}`;
    return structuredClone(previewState);
  },
  async getAiGuide(section?: "yaml"): Promise<string> {
    if (isTauri()) return invoke("get_ai_guide", { section: section ?? null });
    if (isOpenWrt()) {
      const qs = section ? `?section=${encodeURIComponent(section)}` : "";
      return owrtFetch<string>(`/api/ai-guide${qs}`);
    }
    const s = previewState.config.settings;
    const apiPort = s.localApiPort ?? 19198;
    const groups = previewState.config.proxyGroups.map((g) => `\`${g.name}\``).join("、");
    const yamlTutorial = `## Mio YAML 全局覆写编写教程

> **当前实例可用策略组**：${groups}（以及内建目标 \`DIRECT\`、\`REJECT\`）

### 1. 合并规则与专用操作符
- **Map 深度合并**：嵌套对象（\`dns\`、\`tun\`、\`sniffer\`、\`hosts\`、\`experimental\`）会逐键合并，未写字段保留 Mio 默认值；显式设为 \`null\` 可删除键。
- **7 个专用列表操作符**（合并后自动剥离，不污染 Mihomo YAML）：

| 操作符 | 作用位置 | 说明 |
| :--- | :--- | :--- |
| \`prepend-rules\` | \`rules\` 最顶部 | 优先级高于内置与订阅规则 |
| \`append-rules\` | \`MATCH,...\` 兜底规则之前 | 智能插在兜底前确保可命中 |
| \`prepend-proxies\` / \`append-proxies\` | \`proxies\` 顶/末尾 | 追加自定义出站节点 |
| \`prepend-proxy-groups\` / \`append-proxy-groups\` | \`proxy-groups\` 顶/末尾 | 追加自定义策略组 |
| \`append-fake-ip-filter\` | \`dns.fake-ip-filter\` 末尾 | 追加 Fake-IP 绕过域名 |

- **受保护字段**：\`external-controller\`、\`secret\`、\`__mio_probe_in\`、\`__MioProbe\` 由 Mio 托管，自动忽略覆写并告警。

### 2. 常用完整示例
\`\`\`yaml
dns:
  nameserver:
    - https://dns.alidns.com/dns-query
    - https://doh.pub/dns-query
hosts:
  nas.home: 192.168.1.10
prepend-rules:
  - DOMAIN-SUFFIX,corp.internal,DIRECT
append-rules:
  - AND,((NETWORK,UDP),(DST-PORT,443)),REJECT
append-fake-ip-filter:
  - "+.corp.internal"
\`\`\``;
    if (section === "yaml") return yamlTutorial;
    return `# Mio MCP 实时操作手册（预览模式）

> 桌面端对外仅暴露纯 MCP 端点（\`POST /mcp\`），请求需携带 \`Authorization: Bearer <TOKEN>\`。

| 项目 | 当前值 |
| :--- | :--- |
| 原生 MCP 端点（Streamable HTTP） | \`POST http://127.0.0.1:${apiPort}/mcp\` |
| Mihomo 原生控制端口 | \`http://127.0.0.1:${s.controllerPort}\` |
| 混合代理端口 | \`127.0.0.1:${s.mixedPort}\` |

## 全量 MCP 工具分类速查
| 分类 | 核心工具 |
| :--- | :--- |
| 内核与模式 | \`get_state\`、\`start_core\`、\`stop_core\`、\`restart_core\`、\`clear_cache\`、\`set_mode\`、\`toggle_system_proxy\`、\`toggle_tun\`、\`get_generated_yaml\` |
| 策略分组与测速探测 | \`get_proxies\`、\`select_proxy\`、\`test_proxy_delay\`、\`test_group_delay\`、\`save_proxy_group\`、\`delete_proxy_group\`、\`reorder_proxy_groups\`、\`probe_node_exit\` |
| 订阅与自建/链式节点 | \`import_url_subscription\`、\`save_subscription\`、\`toggle_subscription\`、\`activate_single_subscription\`、\`refresh_providers\`、\`save_custom_node\` |
| 分流规则与诊断 | \`save_rule\`、\`toggle_rule\`、\`delete_rule\`、\`query_ruleset_entries\`、\`search_all_rulesets\`、\`test_route\` |
| 设置、同步与覆写 | \`update_settings\`、\`get_global_override\`、\`validate_global_override\`、\`save_global_override\` |

---

${yamlTutorial}`;
  },
};
