import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowRight,
  Check,
  ChevronRight,
  Copy,
  Loader2,
  Network,
  Rss,
  ShieldCheck,
  SignalHigh,
  SignalLow,
  SignalMedium,
  Trash2,
} from "lucide-react";
import { api } from "../lib/api";
import { formatAxisRate, formatBytes, formatRate } from "../lib/format";
import { SlidingTabs } from "./SlidingTabs";
import { OutboundInfo } from "./OutboundInfo";
import { RankIdentity } from "./AppIdentity";
import { useNodeMenu } from "./useNodeMenu";
import { NodeDelayBadge } from "./NodeDelayBadge";
import {
  delayBadgeClass,
  delayToLatencyTier,
  isPhysicalNode,
  splitNodePrefix,
} from "../lib/proxyNodes";
import type {
  AppSettings,
  ConnectionsSnapshot,
  CoreStatus,
  CustomRule,
  ProxiesOverview,
  ProxyMode,
  ProxyNodeItem,
  RuntimeMode,
  Subscription,
  TrafficSnapshot,
  TrafficStatsSnapshot,
} from "../types";

interface HomeViewProps {
  settings: AppSettings;
  core: CoreStatus;
  proxies: ProxiesOverview;
  connections: ConnectionsSnapshot;
  subscriptions: Subscription[];
  rules: CustomRule[];
  traffic: TrafficSnapshot;
  downHistory: number[];
  upHistory: number[];
  searchQuery: string;
  busyTun: boolean;
  runtimeMode?: RuntimeMode;
  windowVisible?: boolean;
  deviceNameByIp?: Record<string, string>;
  upgradingCore?: boolean;
  onProbeNode: (name: string) => void;
  systemProcesses: import("../types").SystemAppProcess[];
  onOpenStats: () => void;
  onCopyText: (text: string, label: string) => unknown;
  testingNodes: Set<string>;
  groupTestProgress: Record<string, { done: number; total: number }>;
  onSetMode: (mode: ProxyMode) => void;
  onToggleSystemProxy: (enable: boolean) => void;
  onToggleTun: (enable: boolean) => void;
  onSelectProxy: (group: string, name: string) => void;
  onTestSingle: (name: string) => void;
  onOpenLogs: () => void;
  onRequestRestartCore: () => void;
  onBootstrapCore?: () => void;
  onCopyProxyCmd?: () => Promise<boolean>;
  onToast?: (message: string) => void;
  onNotifyError?: (message: string) => void;
  onGoTab: (tab: "subscriptions" | "proxies" | "connections") => void;
}

const MAX_QUICK_NODES = 8;

function buildSvgCurve(
  values: number[],
  maxY: number,
  xStart: number,
  xEnd: number,
  yTop: number,
  yBottom: number
): { line: string; area: string } {
  const pts = values.length >= 2 ? values : [0, 0];
  const width = xEnd - xStart;
  const height = yBottom - yTop;
  const coords = pts.map((v, i) => {
    const x = xStart + (i / (pts.length - 1)) * width;
    const ratio = maxY > 0 ? Math.min(1, Math.max(0, v / maxY)) : 0;
    const y = yBottom - ratio * height;
    return [x, y] as const;
  });

  let line = `M${coords[0][0].toFixed(1)},${coords[0][1].toFixed(1)}`;
  for (let i = 1; i < coords.length; i++) {
    const [x0, y0] = coords[i - 1];
    const [x1, y1] = coords[i];
    const cx = ((x0 + x1) / 2).toFixed(1);
    line += ` Q${x0.toFixed(1)},${y0.toFixed(1)} ${cx},${((y0 + y1) / 2).toFixed(1)}`;
  }
  const last = coords[coords.length - 1];
  line += ` L${last[0].toFixed(1)},${last[1].toFixed(1)}`;
  const area = `${line} L${xEnd},${yBottom} L${xStart},${yBottom} Z`;
  return { line, area };
}

export function HomeView({
  settings,
  core,
  proxies,
  connections,
  subscriptions,
  rules,
  traffic,
  downHistory,
  upHistory,
  searchQuery,
  busyTun,
  runtimeMode = "desktop",
  windowVisible = true,
  deviceNameByIp,
  upgradingCore = false,
  onProbeNode, onOpenStats, systemProcesses,
  onCopyText, testingNodes,
  groupTestProgress,
  onSetMode,
  onToggleSystemProxy,
  onToggleTun,
  onSelectProxy,
  onTestSingle,
  onOpenLogs,
  onRequestRestartCore,
  onBootstrapCore,
  onCopyProxyCmd,
  onToast,
  onNotifyError,
  onGoTab,
}: HomeViewProps) {
  const [copiedCmd, setCopiedCmd] = useState(false);

  const enabledSubs = subscriptions.filter((s) => s.enabled);
  const hasSubscriptions = proxies.groups.length > 0;
  const mainGroup = proxies.groups[0];

  const resolved = useMemo(() => {
    if (settings.mode === "direct") {
      return { name: "Direct 本地直连", nodeType: "Direct", delay: 1 as number | null };
    }
    if (!hasSubscriptions || !mainGroup) {
      return {
        name: subscriptions.length === 0 ? "未导入订阅" : "未启用订阅",
        nodeType: "直连待机",
        delay: null as number | null,
      };
    }
    const gmap = new Map(proxies.groups.map((g) => [g.name, g]));
    const nmap = new Map<string, ProxyNodeItem>();
    for (const g of proxies.groups) {
      for (const n of g.nodes) if (!nmap.has(n.name)) nmap.set(n.name, n);
    }
    let cur = mainGroup.resolvedNow || mainGroup.now || "";
    const seen = new Set<string>();
    while (cur && !seen.has(cur)) {
      seen.add(cur);
      const next =
        gmap.get(cur)?.resolvedNow ||
        gmap.get(cur)?.now ||
        nmap.get(cur)?.resolvedNode;
      if (!next || next === cur) break;
      cur = next;
    }
    const name = cur || "DIRECT";
    const leaf = nmap.get(name);
    const directCard = mainGroup.now ? nmap.get(mainGroup.now) : undefined;
    return {
      name,
      nodeType: leaf?.nodeType || directCard?.nodeType || "Direct",
      delay: leaf?.delay ?? directCard?.delay ?? null,
    };
  }, [settings.mode, hasSubscriptions, subscriptions.length, proxies.groups, mainGroup]);

  const tcpCount = useMemo(
    () => connections.connections.filter((c) => c.network === "TCP").length,
    [connections.connections]
  );
  const udpCount = Math.max(0, connections.connections.length - tcpCount);
  const enabledRulesCount = rules.filter((r) => r.enabled).length;

  // Compact Quick-Switch nodes: at most 8 high-priority/low-latency cards from main outbound group
  const quickNodes = useMemo(() => {
    if (!hasSubscriptions || !mainGroup) return [];
    const q = searchQuery.trim().toLowerCase();
    const candidates = q
      ? mainGroup.nodes.filter(
          (n) =>
            n.name.toLowerCase().includes(q) ||
            n.nodeType.toLowerCase().includes(q) ||
            (n.subscriptionName || "").toLowerCase().includes(q)
        )
      : mainGroup.nodes;

    const scored = [...candidates].sort((a, b) => {
      const aSel = a.name === mainGroup.now ? 0 : 1;
      const bSel = b.name === mainGroup.now ? 0 : 1;
      if (aSel !== bSel) return aSel - bSel;

      const aPhys = isPhysicalNode(a) ? 0 : 1;
      const bPhys = isPhysicalNode(b) ? 0 : 1;
      const aHasDelay = Boolean(a.delay && a.delay > 0);
      const bHasDelay = Boolean(b.delay && b.delay > 0);

      // Rank tested low-latency physical nodes right after the selected item
      if (aHasDelay && bHasDelay && aPhys === bPhys) {
        return (a.delay as number) - (b.delay as number);
      }
      if (aPhys === 0 && aHasDelay !== bHasDelay && bPhys === 0) {
        return aHasDelay ? -1 : 1;
      }
      if (aPhys !== bPhys) return aPhys - bPhys;
      if (a.alive !== b.alive) return a.alive ? -1 : 1;
      return 0;
    });

    return scored.slice(0, MAX_QUICK_NODES);
  }, [hasSubscriptions, mainGroup, searchQuery]);

  const mainGroupProgress = mainGroup ? groupTestProgress[mainGroup.name] : undefined;

  const totalTraffic = connections.downloadTotal + connections.uploadTotal;
  const downRatio =
    totalTraffic > 0
      ? Math.round((connections.downloadTotal / totalTraffic) * 100)
      : 0;

  const peakDown = Math.max(...downHistory, traffic.down, 0);
  const peakAll = Math.max(peakDown, ...upHistory, traffic.up, 1024 * 50);
  const niceMax = useMemo(() => {
    const mb = 1024 * 1024;
    if (peakAll < mb) {
      const kbSteps = [100, 250, 500, 1000];
      const kb = peakAll / 1024;
      const found = kbSteps.find((s) => s >= kb * 1.15) || 1000;
      return found * 1024;
    }
    const mbSteps = [2, 5, 10, 15, 25, 50, 100, 250];
    const curMb = peakAll / mb;
    const found = mbSteps.find((s) => s >= curMb * 1.15) || Math.ceil(curMb * 1.2);
    return found * mb;
  }, [peakAll]);

  const yTicks = [1, 0.8, 0.6, 0.4, 0.2, 0].map((r, idx) => ({
    y: 20 + idx * 34,
    label: formatAxisRate(niceMax * r),
  }));

  const [statsDays, setStatsDays] = useState<7 | 30>(7);
  const [statsRankTab, setStatsRankTab] = useState<"apps" | "nodes">("apps");
  const [trafficStats, setTrafficStats] = useState<TrafficStatsSnapshot | null>(null);
  const [clearingStats, setClearingStats] = useState(false);
  const [confirmClearStats, setConfirmClearStats] = useState(false);
  const statsReqSeqRef = useRef(0);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const loadTrafficStats = useCallback(async (days: 7 | 30) => {
    const seq = ++statsReqSeqRef.current;
    try {
      const snap = await api.getTrafficStats(days);
      if (mountedRef.current && seq === statsReqSeqRef.current) {
        setTrafficStats(snap);
      }
    } catch {
      // Ignore transient poll errors
    }
  }, []);

  useEffect(() => {
    if (!windowVisible) return;
    void loadTrafficStats(statsDays);
    const timer = window.setInterval(() => {
      void loadTrafficStats(statsDays);
    }, 30_000);
    return () => window.clearInterval(timer);
  }, [statsDays, windowVisible, loadTrafficStats]);

  useEffect(() => {
    if (!confirmClearStats) return;
    const t = window.setTimeout(() => setConfirmClearStats(false), 3000);
    return () => window.clearTimeout(t);
  }, [confirmClearStats]);

  const handleClearStats = async () => {
    if (clearingStats) return;
    if (!confirmClearStats) {
      setConfirmClearStats(true);
      return;
    }
    setConfirmClearStats(false);
    setClearingStats(true);
    statsReqSeqRef.current += 1;
    try {
      await api.clearTrafficStats();
      await loadTrafficStats(statsDays);
      onToast?.("已清空历史流量统计");
    } catch (err) {
      onNotifyError?.(`清空历史流量统计失败：${String(err)}`);
    } finally {
      if (mountedRef.current) {
        setClearingStats(false);
      }
    }
  };

  const dailyBuckets = trafficStats?.daily ?? [];
  const maxDailyTotal = useMemo(() => {
    const m = dailyBuckets.reduce((acc, b) => Math.max(acc, b.download + b.upload), 0);
    return Math.max(m, 1);
  }, [dailyBuckets]);

  const activeRankItems = useMemo(() => {
    if (!trafficStats) return [];
    const list = statsRankTab === "apps" ? trafficStats.topApps : trafficStats.topNodes;
    return list.slice(0, 4);
  }, [trafficStats, statsRankTab]);

  const maxRankTotal = useMemo(() => {
    const m = activeRankItems.reduce((acc, it) => Math.max(acc, it.download + it.upload), 0);
    return Math.max(m, 1);
  }, [activeRankItems]);

  const downCurve = buildSvgCurve(downHistory, niceMax, 64, 590, 20, 190);
  const upCurve = buildSvgCurve(upHistory, niceMax, 64, 590, 20, 190);

  const menu = useNodeMenu(core.running, testingNodes, onTestSingle, onSelectProxy, onCopyText, onProbeNode, proxies);
  return (
    <div className="workspace-inner">
      {menu.content}
      {/* Section 1: Quick Control Bar */}
      <section aria-label="快捷控制栏" className="card home-toolbar">
        <div className="home-toolbar-left">
          <SlidingTabs
            activeKey={settings.mode}
            role="tablist"
            aria-label="代理模式"
            className="seg-tabs"
          >
            {(
              [
                ["rule", "规则 Rule"],
                ["global", "全局 Global"],
                ["direct", "直连 Direct"],
              ] as const
            ).map(([val, label]) => (
              <button
                key={val}
                type="button"
                role="tab"
                aria-selected={settings.mode === val}
                className={`seg-btn ${settings.mode === val ? "active-blue" : ""}`}
                onClick={() => onSetMode(val)}
              >
                {label}
              </button>
            ))}
          </SlidingTabs>

          <div className="toggle-inline-group">
            {runtimeMode !== "openwrt" && (
              <label className="toggle-label">
                <span>系统代理</span>
                <button
                  type="button"
                  role="switch"
                  aria-checked={settings.systemProxy}
                  className="switch"
                  onClick={() => onToggleSystemProxy(!settings.systemProxy)}
                >
                  <span className="switch-thumb" />
                </button>
              </label>
            )}

            <label className="toggle-label">
              <span>
                {busyTun
                  ? "等待授权..."
                  : runtimeMode === "openwrt"
                    ? "TUN 透明代理"
                    : "TUN 模式"}
              </span>
              <button
                type="button"
                role="switch"
                aria-checked={settings.enableTun}
                disabled={busyTun}
                className="switch"
                onClick={() => !busyTun && onToggleTun(!settings.enableTun)}
              >
                <span className="switch-thumb" />
              </button>
            </label>
          </div>
        </div>
      </section>

      {!core.running && !core.binaryPath && onBootstrapCore && (
        <section
          aria-label="尚未安装 Mihomo 内核"
          className="card"
          style={{
            padding: "12px 16px",
            display: "flex",
            flexWrap: "wrap",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            background: "var(--primary-tint)",
          }}
        >
          <div style={{ minWidth: 0, flex: 1 }}>
            <div style={{ fontSize: 13, fontWeight: 600, color: "var(--on-primary-tint)" }}>
              首次运行尚未检测到 Mihomo 内核二进制文件
            </div>
            <div style={{ fontSize: 12, color: "var(--text-sub)", marginTop: 2 }}>
              点击右侧按钮即可自动从 MetaCubeX/mihomo 下载适配当前架构的内核并拉起运行
            </div>
          </div>
          <button
            type="button"
            className="btn btn-primary btn-sm"
            disabled={upgradingCore}
            onClick={onBootstrapCore}
          >
            {upgradingCore ? (
              <>
                <Loader2 size={13} className="is-spinning" />
                <span>下载安装中...</span>
              </>
            ) : (
              <span>一键在线下载内核</span>
            )}
          </button>
        </section>
      )}

      {!core.running && core.lastError && (
        <section
          aria-label="内核异常告警"
          className="card"
          style={{
            padding: "12px 16px",
            display: "flex",
            flexWrap: "wrap",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            background: "var(--error-bg)",
          }}
        >
          <div style={{ minWidth: 0, flex: 1 }}>
            <div style={{ fontSize: 13, fontWeight: 600, color: "var(--error-fg)" }}>
              Mihomo 内核未能正常启动
            </div>
            <div
              className="mono"
              style={{
                fontSize: 11.5,
                color: "var(--error-fg)",
                opacity: 0.9,
                wordBreak: "break-word",
                marginTop: 2,
              }}
            >
              {core.lastError}
            </div>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
            <button type="button" className="btn btn-secondary btn-sm" onClick={onOpenLogs}>
              查看日志
            </button>
            <button type="button" className="btn btn-danger btn-sm" onClick={onRequestRestartCore}>
              重试启动
            </button>
          </div>
        </section>
      )}

      {/* Section 2: 4-Column KPI Summary Row */}
      <section aria-label="核心状态概览" className="kpi-grid">
        <article
          className="card kpi-card clickable"
          onClick={() => onGoTab(hasSubscriptions ? "proxies" : "subscriptions")}
        >
          <header className="kpi-head">
            <span>当前出站节点</span>
            <span className={`${delayBadgeClass(resolved.delay)} mono`}>
              {!hasSubscriptions
                ? "未配置"
                : resolved.nodeType === "Direct"
                  ? "直连"
                  : resolved.delay
                    ? `${resolved.delay} ms`
                    : "—"}
            </span>
          </header>
          {(() => {
            const parsed = splitNodePrefix(resolved.name);
            return (
              <div>
                <div className="kpi-value-md" title={resolved.name}>
                  {parsed.label}
                </div>
                <div className="kpi-sub" title={resolved.name}>
                  {hasSubscriptions
                    ? [resolved.nodeType, parsed.source, mainGroup?.name || "Proxy"]
                        .filter(Boolean)
                        .join(" · ")
                    : "点击前往「订阅」页导入"}
                </div>
              </div>
            );
          })()}
          {core.running && (mainGroup || settings.mode === "direct" || !subscriptions.length) && (
            <OutboundInfo
              key={String(core.pid ?? 0)}
              node={settings.mode === "direct" || !mainGroup ? "DIRECT" : resolved.name}
              copy={onCopyText}
            />
          )}
        </article>

        <article
          className="card kpi-card clickable"
          onClick={() => onGoTab("connections")}
        >
          <header className="kpi-head">
            <span>当前活跃连接</span>
            <Network size={18} style={{ color: "var(--primary)" }} />
          </header>
          <div>
            <div className="kpi-value-lg mono">{connections.connections.length}</div>
            <div className="kpi-sub mono">
              TCP {tcpCount} · UDP {udpCount} ·{" "}
              {settings.useClientRules ? `规则 ${enabledRulesCount} 条` : "订阅自带规则"}
            </div>
          </div>
        </article>

        <article className="card kpi-card">
          <header className="kpi-head">
            <span style={{ whiteSpace: "nowrap" }}>本地入口</span>
            {onCopyProxyCmd ? (
              <button
                type="button"
                className="kpi-copy-btn"
                title="复制终端代理环境变量命令"
                onClick={() => {
                  void onCopyProxyCmd().then((ok) => {
                    if (ok) {
                      setCopiedCmd(true);
                      window.setTimeout(() => setCopiedCmd(false), 1600);
                    }
                  });
                }}
              >
                {copiedCmd ? <Check size={11} /> : <Copy size={11} />}
                <span>{copiedCmd ? "已复制" : "复制命令"}</span>
              </button>
            ) : (
              <ShieldCheck size={18} style={{ color: "var(--success)" }} />
            )}
          </header>
          <div>
            <div className="kpi-value-md mono">
              {settings.allowLan ? "0.0.0.0" : "127.0.0.1"}:{settings.mixedPort}
            </div>
            <div className="kpi-sub">
              {settings.useClientRules
                ? `多合一模式 · ${enabledSubs.length} 订阅 · ${proxies.totalNodes} 节点`
                : `单订阅独占 · ${subscriptions.length} 配置 · ${proxies.totalNodes} 节点`}
            </div>
          </div>
        </article>
      </section>

      {/* Section 3: Split Real-Time Traffic Speed + Historical Traffic Stats */}
      <div className="traffic-panels-grid">
        <section
          aria-label="实时流量速率曲线"
          className="card card-pad traffic-panel-card"
        >
          <div className="section-head-row">
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <h2 className="section-title">实时流量速率</h2>
              <span className="badge badge-neutral">60s 实时</span>
            </div>
            <div className="chart-legend" style={{ gap: 10, fontSize: 12 }}>
              <span className="chart-legend-item">
                <span className="legend-dot" style={{ background: "var(--download)" }} />
                <span className="mono" style={{ color: "var(--download)", fontWeight: 500 }}>
                  ↓ {formatRate(traffic.down)}
                </span>
              </span>
              <span className="chart-legend-item">
                <span className="legend-dot" style={{ background: "var(--upload)" }} />
                <span className="mono" style={{ color: "var(--upload)", fontWeight: 500 }}>
                  ↑ {formatRate(traffic.up)}
                </span>
              </span>
              <span className="chart-legend-item" title="60 秒下载峰值">
                <span style={{ color: "var(--text-sub)" }}>峰值</span>
                <span className="mono" style={{ color: "var(--text)", fontWeight: 500 }}>
                  {formatRate(peakDown)}
                </span>
              </span>
            </div>
          </div>

          <div className="chart-svg-wrap" style={{ flex: 1, minHeight: 196 }}>
            <svg
              viewBox="0 0 600 220"
              style={{ width: "100%", height: "100%", display: "block", overflow: "visible" }}
              role="img"
              aria-label="过去60秒实时上传与下载速率折线图"
            >
              <defs>
                <linearGradient id="downloadGrad" x1="0" y1="0" x2="0" y2="1">
                  <stop offset="0%" stopColor="var(--download)" stopOpacity="0.22" />
                  <stop offset="100%" stopColor="var(--download)" stopOpacity="0.01" />
                </linearGradient>
                <linearGradient id="uploadGrad" x1="0" y1="0" x2="0" y2="1">
                  <stop offset="0%" stopColor="var(--upload)" stopOpacity="0.20" />
                  <stop offset="100%" stopColor="var(--upload)" stopOpacity="0.01" />
                </linearGradient>
              </defs>

              <g stroke="var(--border)" strokeWidth="1" strokeDasharray="3 3">
                {yTicks.slice(0, 5).map((t) => (
                  <line key={t.y} x1="64" y1={t.y} x2="590" y2={t.y} />
                ))}
              </g>
              <line x1="64" y1="190" x2="590" y2="190" stroke="var(--border)" strokeWidth="1" />

              <g stroke="var(--surface-container)" strokeWidth="1">
                <line x1="196" y1="20" x2="196" y2="190" />
                <line x1="327" y1="20" x2="327" y2="190" />
                <line x1="459" y1="20" x2="459" y2="190" />
                <line x1="590" y1="20" x2="590" y2="190" />
              </g>

              <g fill="var(--text-sub)" fontFamily="var(--font-mono)" fontSize="11">
                {yTicks.map((t) => (
                  <text key={t.y} x="58" y={t.y + 4} textAnchor="end">
                    {t.label}
                  </text>
                ))}
              </g>

              <g fill="var(--text-sub)" fontFamily="var(--font-mono)" fontSize="11">
                <text x="64" y="210" textAnchor="start">
                  60s
                </text>
                <text x="327" y="210" textAnchor="middle">
                  30s
                </text>
                <text x="590" y="210" textAnchor="end">
                  0s (实时)
                </text>
              </g>

              <path d={downCurve.area} fill="url(#downloadGrad)" />
              <path
                d={downCurve.line}
                fill="none"
                stroke="var(--download)"
                strokeWidth="2.5"
                strokeLinecap="round"
              />

              <path d={upCurve.area} fill="url(#uploadGrad)" />
              <path
                d={upCurve.line}
                fill="none"
                stroke="var(--upload)"
                strokeWidth="2"
                strokeLinecap="round"
              />
            </svg>
          </div>
        </section>

        <section
          aria-label="历史流量统计"
          className="card card-pad traffic-panel-card"
        >
          <div className="section-head-row">
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <h2 className="section-title">
                <button
                  type="button"
                  className="text-link"
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 3,
                    font: "inherit",
                    color: "var(--text)",
                  }}
                  onClick={onOpenStats}
                  title="查看完整流量统计详情"
                >
                  <span>历史流量统计</span>
                  <ChevronRight size={14} style={{ display: "block", color: "var(--text-sub)" }} />
                </button>
              </h2>
              <span className="badge badge-neutral">
                近 {statsDays} 天
              </span>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
              <div className="stats-rank-tabs" role="tablist" aria-label="统计周期">
                <button
                  type="button"
                  role="tab"
                  aria-selected={statsDays === 7}
                  className={`stats-rank-tab ${statsDays === 7 ? "active" : ""}`}
                  onClick={() => setStatsDays(7)}
                >
                  7天
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={statsDays === 30}
                  className={`stats-rank-tab ${statsDays === 30 ? "active" : ""}`}
                  onClick={() => setStatsDays(30)}
                >
                  30天
                </button>
              </div>
              <button
                type="button"
                className={`btn btn-xs ${confirmClearStats ? "btn-danger" : "btn-ghost"}`}
                aria-label={confirmClearStats ? "确认清空历史流量统计" : "清空历史流量统计"}
                title={confirmClearStats ? "再次点击确认清空全部历史统计" : "清空历史流量统计"}
                disabled={clearingStats}
                onClick={() => void handleClearStats()}
                style={{ padding: confirmClearStats ? "3px 8px" : "4px 6px", fontSize: 11.5 }}
              >
                <Trash2 size={12} />
                {confirmClearStats && <span>确认清空</span>}
              </button>
            </div>
          </div>

          <div className="stats-summary-strip">
            <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
              <span style={{ whiteSpace: "nowrap" }} title={`本次核心运行累计 · 下行占比 ${downRatio}%`}>
                本次{" "}
                <strong className="mono" style={{ color: "var(--text)" }}>
                  {formatBytes(totalTraffic)}
                </strong>
              </span>
              <span style={{ whiteSpace: "nowrap" }}>
                今日{" "}
                <strong className="mono" style={{ color: "var(--primary)" }}>
                  {trafficStats
                    ? formatBytes(trafficStats.todayDownload + trafficStats.todayUpload)
                    : "—"}
                </strong>
              </span>
              <span style={{ whiteSpace: "nowrap" }}>
                近{statsDays}天{" "}
                <strong className="mono" style={{ color: "var(--text)" }}>
                  {trafficStats
                    ? formatBytes(trafficStats.totalDownload + trafficStats.totalUpload)
                    : "—"}
                </strong>
              </span>
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <span className="mono" style={{ color: "var(--download)", whiteSpace: "nowrap" }}>
                ↓ {trafficStats ? formatBytes(trafficStats.totalDownload) : "—"}
              </span>
              <span className="mono" style={{ color: "var(--upload)", whiteSpace: "nowrap" }}>
                ↑ {trafficStats ? formatBytes(trafficStats.totalUpload) : "—"}
              </span>
            </div>
          </div>

          <div className="stats-bar-wrap">
            <svg
              viewBox="0 0 560 112"
              style={{ width: "100%", height: "100%", display: "block", overflow: "visible" }}
              role="img"
              aria-label={`近 ${statsDays} 天每日流量柱状图`}
            >
              <line x1="6" y1="88" x2="554" y2="88" stroke="var(--divider)" strokeWidth="1" />
              {dailyBuckets.map((bucket, idx) => {
                const count = Math.max(dailyBuckets.length, 1);
                const plotW = 544;
                const slotW = plotW / count;
                const barW = Math.max(4, Math.min(28, slotW * 0.62));
                const x = 8 + idx * slotW + (slotW - barW) / 2;
                const total = bucket.download + bucket.upload;
                const totalH = total > 0 ? Math.max(3, (total / maxDailyTotal) * 76) : 2;
                const rawDownH = total > 0 ? (bucket.download / total) * totalH : 0;
                const renderedDownH = bucket.download > 0 ? Math.max(1.5, rawDownH) : 0;
                const renderedUpH =
                  bucket.upload > 0
                    ? Math.max(1.5, Math.min(totalH - renderedDownH, totalH))
                    : 0;
                const yDown = 88 - renderedDownH;
                const yUp = yDown - renderedUpH;
                const showLabel =
                  dailyBuckets.length <= 7 ||
                  idx === 0 ||
                  idx === dailyBuckets.length - 1 ||
                  (idx % 6 === 0 && dailyBuckets.length - 1 - idx >= 3);
                const shortDate = bucket.date.slice(5);
                return (
                  <g key={bucket.date}>
                    <title>
                      {`${bucket.date}  总计 ${formatBytes(total)} (↓ ${formatBytes(bucket.download)} / ↑ ${formatBytes(bucket.upload)})`}
                    </title>
                    {total > 0 ? (
                      <>
                        {renderedDownH > 0 && (
                          <rect
                            x={x}
                            y={yDown}
                            width={barW}
                            height={renderedDownH}
                            rx={2}
                            fill="var(--download)"
                            opacity="0.88"
                          />
                        )}
                        {renderedUpH > 0 && (
                          <rect
                            x={x}
                            y={yUp}
                            width={barW}
                            height={renderedUpH}
                            rx={2}
                            fill="var(--upload)"
                            opacity="0.88"
                          />
                        )}
                      </>
                    ) : (
                      <rect
                        x={x}
                        y={86}
                        width={barW}
                        height={2}
                        rx={1}
                        fill="var(--divider)"
                      />
                    )}
                    {showLabel && (
                      <text
                        x={x + barW / 2}
                        y={104}
                        textAnchor="middle"
                        fill="var(--text-sub)"
                        fontFamily="var(--font-mono)"
                        fontSize="10"
                      >
                        {shortDate}
                      </text>
                    )}
                  </g>
                );
              })}
            </svg>
          </div>

          <div className="stats-rank-box">
            <div className="stats-rank-head">
              <div className="stats-rank-tabs" role="tablist" aria-label="流量排行维度">
                <button
                  type="button"
                  role="tab"
                  aria-selected={statsRankTab === "apps"}
                  className={`stats-rank-tab ${statsRankTab === "apps" ? "active" : ""}`}
                  onClick={() => setStatsRankTab("apps")}
                >
                  {runtimeMode === "openwrt" || trafficStats?.isOpenwrt ? "Top 设备" : "Top 应用"}
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={statsRankTab === "nodes"}
                  className={`stats-rank-tab ${statsRankTab === "nodes" ? "active" : ""}`}
                  onClick={() => setStatsRankTab("nodes")}
                >
                  Top 节点
                </button>
              </div>
              <span style={{ fontSize: 11, color: "var(--text-sub)" }}>
                {trafficStats?.totalConnections ? `${trafficStats.totalConnections} 次连接` : "按流量排序"}
              </span>
            </div>

            {activeRankItems.length === 0 ? (
              <div style={{ fontSize: 12, color: "var(--text-sub)", padding: "6px 0" }}>
                暂无历史流量记录，核心运行产生连接后将自动统计
              </div>
            ) : (
              <div className="stats-rank-list">
                {activeRankItems.map((item) => {
                  const total = item.download + item.upload;
                  const pct = Math.max(4, Math.round((total / maxRankTotal) * 100));
                  const isOwrtStats = runtimeMode === "openwrt" || Boolean(trafficStats?.isOpenwrt);
                  const deviceRemark =
                    statsRankTab === "apps" && isOwrtStats ? deviceNameByIp?.[item.name] : undefined;
                  const label =
                    statsRankTab === "nodes"
                      ? item.name === "DIRECT"
                        ? "直连"
                        : item.name === "COMPATIBLE"
                          ? "兼容占位"
                          : item.name === "REJECT" || item.name === "REJECT-DROP"
                            ? "拦截"
                            : splitNodePrefix(item.name).label
                      : deviceRemark
                        ? `${deviceRemark} (${item.name})`
                        : item.name;
                  return (
                    <div key={item.name} className="stats-rank-row" title={item.name}>
                      <div className="stats-rank-meta">
                        <span className="stats-rank-name">{statsRankTab === "apps" ? <RankIdentity apps={systemProcesses} router={isOwrtStats} name={item.name} devices={deviceNameByIp} /> : label}</span>
                        <span className="mono" style={{ color: "var(--text-sub)", flexShrink: 0 }}>
                          {formatBytes(total)}
                        </span>
                      </div>
                      <div className="stats-rank-track">
                        <div className="stats-rank-fill" style={{ width: `${pct}%` }} />
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        </section>
      </div>

      {/* Section 4: Slim Quick Node Switcher (max 8 nodes + link to Proxies) */}
      <section
        aria-label="快捷切点"
        className="card card-pad"
        style={{ display: "flex", flexDirection: "column", gap: 12 }}
      >
        <div className="section-head-row">
          <div>
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <h2 className="section-title">快捷切点</h2>
              {mainGroupProgress && (
                <span className="badge badge-primary mono">
                  <Loader2 size={11} className="is-spinning" />
                  测速 {mainGroupProgress.done}/{mainGroupProgress.total}
                </span>
              )}
            </div>
            <p className="section-sub">
              {hasSubscriptions && mainGroup
                ? `当前主策略组：${mainGroup.name} · 展示前 ${quickNodes.length} 个精选低延迟节点`
                : core.running
                  ? "当前未导入或未启用任何订阅，所有流量默认直连"
                  : "正在启动 Mihomo 内核..."}
            </p>
          </div>

          {hasSubscriptions && (
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={() => onGoTab("proxies")}
            >
              <span>管理全部节点</span>
              <ArrowRight size={13} />
            </button>
          )}
        </div>

        {!hasSubscriptions ? (
          <div className="empty-state-box">
            <span className="empty-state-icon">
              <Rss size={20} />
            </span>
            <div style={{ fontWeight: 600, color: "var(--text)", fontSize: 14 }}>
              暂未导入订阅配置
            </div>
            <div style={{ fontSize: 13 }}>
              导入远程订阅链接或本地 YAML 配置文件后，此处将自动展示主策略组的快捷切点
            </div>
            <button
              type="button"
              className="btn btn-primary"
              style={{ marginTop: 4 }}
              onClick={() => onGoTab("subscriptions")}
            >
              前往订阅页导入
            </button>
          </div>
        ) : quickNodes.length === 0 ? (
          <div className="empty-state-box" style={{ padding: "24px 16px" }}>
            <div style={{ fontSize: 13 }}>当前搜索条件下没有匹配的快捷节点</div>
          </div>
        ) : (
          <div className="node-grid-4">
            {quickNodes.map((node) => {
              const selected = mainGroup?.now === node.name;
              const canSelect = mainGroup?.groupType === "Selector";
              const isTesting = testingNodes.has(node.name);
              const d = node.delay;
              const tier = delayToLatencyTier(d, node.alive);
              const parsed = splitNodePrefix(node.name);
              const sourceLabel = node.subscriptionName || parsed.source;
              const nodeTooltip = [
                parsed.label,
                `协议：${node.nodeType}`,
                sourceLabel ? `订阅来源：${sourceLabel}` : null,
                isTesting
                  ? "状态：正在测速..."
                  : node.nodeType === "Direct"
                    ? "延迟：1 ms"
                    : d && d > 0
                      ? `延迟：${d} ms`
                      : node.alive === false
                        ? "状态：超时"
                        : null,
              ]
                .filter(Boolean)
                .join("\n");
              return (
                <button
                  key={node.name}
                  type="button"
                  {...menu.bind(node, mainGroup?.name ?? "", canSelect && !selected)}
                  className={`node-card ${selected ? "selected" : ""}`}
                  onClick={() => {
                    if (!mainGroup) return;
                    if (canSelect) onSelectProxy(mainGroup.name, node.name);
                    else onTestSingle(node.name);
                  }}
                  title={nodeTooltip}
                >
                  <header className="node-card-head">
                    <span className="node-card-name">{parsed.label}</span>
                    <NodeDelayBadge
                      node={node}
                      testing={isTesting}
                      running={core.running}
                      onTest={onTestSingle}
                    />
                  </header>
                  <div className="node-card-foot">
                    <span
                      style={{
                        minWidth: 0,
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                      }}
                    >
                      {sourceLabel
                        ? `${node.nodeType} · ${sourceLabel}`
                        : node.nodeType}
                    </span>
                    {isTesting ? (
                      <Loader2
                        size={13}
                        className="is-spinning"
                        style={{ color: "var(--primary)", flexShrink: 0 }}
                      />
                    ) : tier === "fast" ? (
                      <SignalHigh size={15} style={{ color: "var(--success)", flexShrink: 0 }} />
                    ) : tier === "good" ? (
                      <SignalHigh size={15} style={{ color: "var(--primary)", flexShrink: 0 }} />
                    ) : tier === "slow" ? (
                      <SignalMedium size={15} style={{ color: "var(--warning)", flexShrink: 0 }} />
                    ) : tier === "bad" ? (
                      <SignalLow size={15} style={{ color: "var(--error)", flexShrink: 0 }} />
                    ) : (
                      <SignalLow size={15} style={{ color: "var(--text-muted)", flexShrink: 0 }} />
                    )}
                  </div>
                </button>
              );
            })}
          </div>
        )}
      </section>
    </div>
  );
}
