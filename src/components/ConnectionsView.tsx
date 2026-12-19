import { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  AlertCircle,
  AppWindow,
  ArrowDown,
  ArrowRight,
  ArrowUp,
  Filter,
  Globe,
  MonitorSmartphone,
  Pause,
  Play,
  Plus,
  GitFork,
  PlusCircle,
  X,
} from "lucide-react";
import { formatBytes, formatDuration, formatRate } from "../lib/format";
import { resolveTopLevelApp } from "../lib/processGroup";
import { Modal } from "./Modal";
import { RoutePipeline, buildConnectionPipelineStages } from "./RoutePipeline";
import { TrafficStatsView } from "./TrafficStatsView";
import { AppIcon } from "./AppIdentity";
import { SlidingTabs } from "./SlidingTabs";
import type {
  ConnectionItem,
  ConnectionsSnapshot,
  RuntimeMode,
  SystemAppProcess,
  TrafficSnapshot,
} from "../types";

export type ClosedConnectionItem = ConnectionItem & { closedAt?: number };

type ConnTab = "active" | "processes" | "closed" | "stats";
type RouteFilter = "all" | "proxy" | "direct" | "reject";
type ProcFilter = "all" | "connected" | "proxy" | "direct" | "reject";
type SortBy = "newest" | "rate" | "traffic";
type ProcessSortBy = "count" | "rate" | "traffic" | "memory";

interface ConnectionsViewProps {
  initialStats?: boolean;
  windowVisible?: boolean;
  onToast?: (msg: string, isErr?: boolean) => void;
  runtimeMode?: RuntimeMode;
  coreRunning?: boolean;
  systemProxyEnabled?: boolean;
  tunEnabled?: boolean;
  mixedPort?: number;
  snapshot: ConnectionsSnapshot;
  closedConnections: ClosedConnectionItem[];
  systemProcesses?: SystemAppProcess[];
  traffic: TrafficSnapshot;
  paused: boolean;
  searchQuery: string;
  deviceNameByIp?: Record<string, string>;
  proxyGroupNames?: ReadonlySet<string>;
  onGoHome?: () => void;
  onTogglePause: () => void;
  onCloseOne: (id: string) => void;
  onCloseMany?: (ids: string[], label: string) => void;
  onQuickCreateRule?: (host: string, currentlyDirect: boolean) => void;
  onQuickCreateProcessRule?: (process: string, currentlyDirect: boolean) => void;
  onQuickSetDevicePolicy?: (sourceIp: string) => void;
  onRequestCloseAll: () => void;
  onProbeNode?: (nodeName: string) => void;
}

interface ProcessGroupRow {
  key: string;
  label: string;
  primaryRawProcess: string | null;
  rawProcesses: string[];
  exePath: string;
  systemProcessCount: number;
  memoryBytes: number;
  isRunningApp: boolean;
  sourceIp: string | null;
  isRealProcess: boolean;
  connections: ConnectionItem[];
  proxyCount: number;
  directCount: number;
  rejectCount: number;
  downRate: number;
  upRate: number;
  totalBytes: number;
  proxyBytes: number;
  hasHighRateProxy: boolean;
  topHosts: string[];
  primaryOutbound: {
    label: string;
    tone: "proxy" | "direct" | "reject" | "idle";
  };
}

const LARGE_PROXY_CONN_BYTES = 20 * 1024 * 1024;
const LARGE_PROXY_PROC_BYTES = 50 * 1024 * 1024;
const HIGH_RATE_NODE_RE =
  /(?:高倍|(?:^|[^0-9a-z.])(?:1\.0*[1-9][0-9]*|1[0-9]+(?:\.[0-9]+)?|[2-9][0-9]*(?:\.[0-9]+)?)[x×](?:$|[^0-9a-z])|(?:^|[^0-9.])(?:1\.0*[1-9][0-9]*|1[0-9]+(?:\.[0-9]+)?|[2-9][0-9]*(?:\.[0-9]+)?)倍|(?:^|[^0-9a-z])×(?:1\.0*[1-9][0-9]*|1[0-9]+(?:\.[0-9]+)?|[2-9][0-9]*(?:\.[0-9]+)?)(?:$|[^0-9a-z.])|(?:^|[^0-9a-z])x(?:1\.0*[1-9][0-9]*|[2-9](?:\.[0-9]+)?|1[0-9]|20)(?:$|[^0-9a-z.]))/i;

function isHighRateNode(nodeLabel: string): boolean {
  return HIGH_RATE_NODE_RE.test(nodeLabel);
}

function isIpLiteral(host: string): boolean {
  const h = host.trim();
  if (!h) return true;
  if (/^\d{1,3}(\.\d{1,3}){3}$/.test(h)) return true;
  return h.includes(":") && /^\[?[0-9a-fA-F:]+\]?$/.test(h);
}

function formatHostPort(host: string, dstPort: string): string {
  const h = host.trim();
  const p = dstPort.trim();
  if (!p) return h;
  if (h.includes(":") && !h.startsWith("[")) return `[${h}]:${p}`;
  return `${h}:${p}`;
}

function parseOutbound(chains: string[]): {
  isDirect: boolean;
  isReject: boolean;
  nodeLabel: string;
  groupPath: string;
  fullText: string;
} {
  const cleaned = chains
    .map((item) => item.replace(/^\[[^\]]+\]\s*/, "").trim() || item.trim())
    .filter(Boolean);

  if (cleaned.length === 0) {
    return {
      isDirect: true,
      isReject: false,
      nodeLabel: "Direct 本地直连",
      groupPath: "",
      fullText: "Direct 本地直连",
    };
  }

  const last = cleaned[cleaned.length - 1];
  const lastUpper = last.toUpperCase();
  const isDirect = lastUpper === "DIRECT";
  const isReject = lastUpper === "REJECT" || lastUpper === "REJECT-DROP";
  const parents = cleaned.slice(0, -1);
  const groupPath = parents.join(" ▸ ");
  const nodeLabel = isDirect
    ? "Direct 本地直连"
    : isReject
      ? "REJECT 已拦截"
      : last;

  return {
    isDirect,
    isReject,
    nodeLabel,
    groupPath,
    fullText: cleaned.join(" ▸ "),
  };
}

function isLocalBroadcastOrMulticast(host: string): boolean {
  const bare = host.trim().replace(/^\[|\]$/g, "");
  if (!bare) return false;
  if (
    bare === "255.255.255.255" ||
    bare === "0.0.0.0" ||
    bare === "::" ||
    bare.startsWith("169.254.") ||
    bare.startsWith("fe80:") ||
    bare.startsWith("ff")
  ) {
    return isIpLiteral(bare);
  }
  const m = /^(\d{1,3})\.\d{1,3}\.\d{1,3}\.\d{1,3}$/.exec(bare);
  if (m) {
    const first = Number(m[1]);
    return first >= 224 && first <= 239;
  }
  return false;
}

function isSystemNoise(c: ConnectionItem): boolean {
  const { isDirect } = parseOutbound(c.chains);
  if (!isDirect) return false;

  const proc = c.process.trim().toLowerCase();
  const host = c.host.trim().toLowerCase();
  const port = c.dstPort.trim();

  if (proc.includes("mihomo")) return true;

  if (port === "53" || port === "123" || port === "5353") {
    return true;
  }

  if (
    (!proc || proc.includes("mihomo")) &&
    (host === "dns.alidns.com" ||
      host === "doh.pub" ||
      host === "dns.google" ||
      host === "cloudflare-dns.com")
  ) {
    return true;
  }

  if (!proc && isLocalBroadcastOrMulticast(host)) {
    return true;
  }

  return false;
}

function isRealUserProcess(raw: string): boolean {
  const p = raw.trim();
  if (!p) return false;
  const lower = p.toLowerCase().replace(/\.exe$/i, "");
  return (
    !lower.includes("mihomo") &&
    lower !== "kaze" &&
    lower !== "kaze-openwrt" &&
    lower !== "mio" &&
    lower !== "tun"
  );
}

function isRealLanSourceIp(raw?: string): boolean {
  const ip = (raw || "").trim();
  if (!ip) return false;
  if (ip === "127.0.0.1" || ip === "::1" || ip === "0.0.0.0" || ip === "::") {
    return false;
  }
  return true;
}

function formatProcessLabel(
  c: ConnectionItem,
  runtimeMode: RuntimeMode,
  deviceNameByIp?: Record<string, string>
): string {
  if (runtimeMode === "openwrt" && isRealLanSourceIp(c.sourceIp)) {
    const ip = c.sourceIp!.trim();
    const remark = deviceNameByIp?.[ip];
    return remark ? `${remark} (${ip})` : ip;
  }
  if (c.process.trim()) return c.process;
  if (c.connType === "Tun") return "系统 / TUN 底层";
  return c.connType || "系统进程";
}

interface QuickMenuState {
  conn: ConnectionItem;
  currentlyDirect: boolean;
  x: number;
  y: number;
}

export function ConnectionsView({
  initialStats,
  windowVisible = true,
  onToast,
  runtimeMode = "desktop",
  coreRunning = true,
  systemProxyEnabled = true,
  tunEnabled = false,
  mixedPort = 7897,
  snapshot,
  closedConnections,
  systemProcesses = [],
  traffic,
  paused,
  searchQuery,
  deviceNameByIp,
  proxyGroupNames,
  onGoHome,
  onTogglePause,
  onCloseOne,
  onCloseMany,
  onQuickCreateRule,
  onQuickCreateProcessRule,
  onQuickSetDevicePolicy,
  onRequestCloseAll,
  onProbeNode,
}: ConnectionsViewProps) {
  const apps = useMemo(() => new Map(systemProcesses.map(a => ["sysapp:" + a.key, a])), [systemProcesses]);
  const [tab, setTab] = useState<ConnTab>(initialStats ? "stats" : "active");
  const [routeFilter, setRouteFilter] = useState<RouteFilter>("all");
  const [procFilter, setProcFilter] = useState<ProcFilter>("all");
  const [hideNoise, setHideNoise] = useState(true);
  const [sortBy, setSortBy] = useState<SortBy>("newest");
  const [processSortBy, setProcessSortBy] = useState<ProcessSortBy>("count");
  const [selectedProcessKey, setSelectedProcessKey] = useState<string | null>(null);
  const [pipelineConn, setPipelineConn] = useState<ClosedConnectionItem | null>(null);
  const selectedProcessFallbackRef = useRef<ProcessGroupRow | null>(null);
  const [quickMenu, setQuickMenu] = useState<QuickMenuState | null>(null);
  const quickMenuRef = useRef<HTMLDivElement>(null);

  const isOpenWrt = runtimeMode === "openwrt";
  // OpenWrt routers disable process lookup (dedicated Devices tab handles LAN devices)
  const effectiveTab: ConnTab = isOpenWrt && tab === "processes" ? "active" : tab;

  useEffect(() => {
    if (!quickMenu) return;
    const onPointerDown = (e: PointerEvent) => {
      if (quickMenuRef.current && quickMenuRef.current.contains(e.target as Node)) {
        return;
      }
      setQuickMenu(null);
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") setQuickMenu(null);
    };
    const onScroll = () => setQuickMenu(null);
    window.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("scroll", onScroll, true);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("scroll", onScroll, true);
    };
  }, [Boolean(quickMenu)]);

  // Track per-connection download/upload deltas to display live rate column
  const prevRef = useRef<Map<string, { down: number; up: number; ts: number }>>(new Map());
  const [rates, setRates] = useState<Record<string, { down: number; up: number }>>({});

  useEffect(() => {
    const now = Date.now();
    const nextRates: Record<string, { down: number; up: number }> = {};
    const nextMap = new Map<string, { down: number; up: number; ts: number }>();

    for (const c of snapshot.connections) {
      const prev = prevRef.current.get(c.id);
      if (prev) {
        const dt = Math.max(0.5, (now - prev.ts) / 1000);
        nextRates[c.id] = {
          down: Math.max(0, (c.download - prev.down) / dt),
          up: Math.max(0, (c.upload - prev.up) / dt),
        };
      } else {
        nextRates[c.id] = { down: 0, up: 0 };
      }
      nextMap.set(c.id, { down: c.download, up: c.upload, ts: now });
    }
    prevRef.current = nextMap;
    setRates(nextRates);
  }, [snapshot.connections]);

  const q = searchQuery.trim().toLowerCase();

  const matchesConnectionSearch = (c: ConnectionItem, query: string) =>
    !query ||
    c.host.toLowerCase().includes(query) ||
    c.dstPort.toLowerCase().includes(query) ||
    (c.sourceIp || "").toLowerCase().includes(query) ||
    Boolean(c.sourceIp && deviceNameByIp?.[c.sourceIp]?.toLowerCase().includes(query)) ||
    c.process.toLowerCase().includes(query) ||
    resolveTopLevelApp(c.process, c.processPath || "", c.connType)
      .label.toLowerCase()
      .includes(query) ||
    c.rule.toLowerCase().includes(query) ||
    c.rulePayload.toLowerCase().includes(query) ||
    c.chains.join(" ").toLowerCase().includes(query);

  // Per-tab connection counts (always consistent with searchQuery & hideNoise)
  const computeConnStats = (list: ConnectionItem[]) => {
    let proxy = 0;
    let direct = 0;
    let reject = 0;
    let noiseTotal = 0;
    let searchMatchedNoise = 0;

    for (const c of list) {
      const noisy = isSystemNoise(c);
      const matched = matchesConnectionSearch(c, q);
      if (noisy) {
        noiseTotal += 1;
        if (q && matched) searchMatchedNoise += 1;
      }
      if (!matched) continue;
      if (hideNoise && noisy) continue;

      const { isDirect, isReject } = parseOutbound(c.chains);
      if (isDirect) direct += 1;
      else if (isReject) reject += 1;
      else proxy += 1;
    }

    return {
      visibleTotal: proxy + direct + reject,
      proxy,
      direct,
      reject,
      noise: noiseTotal,
      searchMatchedNoise,
    };
  };

  const activeConnStats = useMemo(
    () => computeConnStats(snapshot.connections),
    [snapshot.connections, hideNoise, q, deviceNameByIp]
  );

  const closedConnStats = useMemo(
    () => computeConnStats(closedConnections),
    [closedConnections, hideNoise, q, deviceNameByIp]
  );

  const activeBaseList = effectiveTab === "closed" ? closedConnections : snapshot.connections;
  const currentConnStats = effectiveTab === "closed" ? closedConnStats : activeConnStats;
  const effectiveSortBy: SortBy =
    effectiveTab === "closed" && sortBy === "rate" ? "newest" : sortBy;

  // Flat connection rows for `active` / `closed` tabs (100% matches currentConnStats!)
  const rows = useMemo(() => {
    const filtered = activeBaseList.filter((c) => {
      if (!matchesConnectionSearch(c, q)) return false;
      if (hideNoise && isSystemNoise(c)) return false;
      const { isDirect, isReject } = parseOutbound(c.chains);
      if (routeFilter === "proxy" && (isDirect || isReject)) return false;
      if (routeFilter === "direct" && !isDirect) return false;
      if (routeFilter === "reject" && !isReject) return false;
      return true;
    });

    if (effectiveSortBy === "newest") {
      return filtered;
    }

    const sorted = [...filtered];
    if (effectiveSortBy === "rate") {
      sorted.sort((a, b) => {
        const ra = (rates[a.id]?.down ?? 0) + (rates[a.id]?.up ?? 0);
        const rb = (rates[b.id]?.down ?? 0) + (rates[b.id]?.up ?? 0);
        if (rb !== ra) return rb - ra;
        return b.download + b.upload - (a.download + a.upload);
      });
    } else if (effectiveSortBy === "traffic") {
      sorted.sort((a, b) => b.download + b.upload - (a.download + a.upload));
    }
    return sorted;
  }, [activeBaseList, hideNoise, routeFilter, q, effectiveSortBy, rates, deviceNameByIp]);

  // Build merged Task-Manager top-level app list (Desktop only; OpenWrt uses dedicated Devices tab)
  const allProcessRows = useMemo<ProcessGroupRow[]>(() => {
    if (isOpenWrt) return [];
    interface Bucket {
      key: string;
      label: string;
      sourceIp: string | null;
      isSystem: boolean;
      isRunningApp: boolean;
      ruleProcessName: string | null;
      exePath: string;
      systemProcessCount: number;
      memoryBytes: number;
      childNames: string[];
      rawProcessCounts: Map<string, number>;
      connections: ConnectionItem[];
      proxyCount: number;
      directCount: number;
      rejectCount: number;
      downRate: number;
      upRate: number;
      totalBytes: number;
      proxyBytes: number;
      highRateProxyBytes: number;
      hostSet: Set<string>;
      outboundCounts: Map<
        string,
        { label: string; tone: "proxy" | "direct" | "reject"; count: number }
      >;
    }

    const buckets = new Map<string, Bucket>();
    const procNameToBucketKey = new Map<string, string>();
    const labelToBucketKey = new Map<string, string>();

    // 1. Seed Desktop / Preview list with real running top-level OS applications
    if (!isOpenWrt) {
      for (const sp of systemProcesses) {
        const bKey = `sysapp:${sp.key}`;
        buckets.set(bKey, {
          key: bKey,
          label: sp.name,
          sourceIp: null,
          isSystem: false,
          isRunningApp: true,
          ruleProcessName: sp.ruleProcessName,
          exePath: sp.exePath,
          systemProcessCount: sp.processCount,
          memoryBytes: sp.memoryBytes,
          childNames: sp.childNames,
          rawProcessCounts: new Map(),
          connections: [],
          proxyCount: 0,
          directCount: 0,
          rejectCount: 0,
          downRate: 0,
          upRate: 0,
          totalBytes: 0,
          proxyBytes: 0,
          highRateProxyBytes: 0,
          hostSet: new Set(),
          outboundCounts: new Map(),
        });

        const keysToRegister = new Set<string>([
          sp.key.toLowerCase(),
          sp.ruleProcessName.toLowerCase(),
          sp.ruleProcessName.replace(/\.exe$/i, "").toLowerCase(),
          ...sp.childNames.map((n) => n.toLowerCase()),
          ...sp.childNames.map((n) => n.replace(/\.exe$/i, "").toLowerCase()),
        ]);
        for (const k of keysToRegister) {
          if (k) procNameToBucketKey.set(k, bKey);
        }
        labelToBucketKey.set(sp.name.toLowerCase(), bKey);
      }
    }

    // 2. Fold active Mihomo connections into matching OS app buckets (or LAN devices on OpenWrt)
    for (const c of snapshot.connections) {
      if (hideNoise && isSystemNoise(c)) continue;

      let bucketKey = "";
      let fallbackLabel = "";
      let fallbackSourceIp: string | null = null;
      let fallbackIsSystem = false;

      if (isOpenWrt) {
        if (isRealLanSourceIp(c.sourceIp)) {
          const ip = c.sourceIp!.trim();
          const remark = deviceNameByIp?.[ip];
          bucketKey = `ip:${ip}`;
          fallbackLabel = remark ? `${remark} (${ip})` : ip;
          fallbackSourceIp = ip;
          fallbackIsSystem = false;
        } else {
          const app = resolveTopLevelApp(c.process, c.processPath || "", c.connType);
          if (!app.isSystem) {
            bucketKey = app.key;
            fallbackLabel = app.label;
            fallbackIsSystem = false;
          } else {
            bucketKey = "sys:router";
            fallbackLabel = "路由器本机 / TUN";
            fallbackIsSystem = true;
          }
        }
      } else {
        const rawProc = c.process.trim();
        const lowProc = rawProc.toLowerCase();
        const lowNoExt = lowProc.replace(/\.exe$/i, "");
        const resolved = resolveTopLevelApp(rawProc, c.processPath || "", c.connType);

        const matchedSysKey =
          (isRealUserProcess(rawProc) &&
            (procNameToBucketKey.get(lowProc) ||
              procNameToBucketKey.get(lowNoExt) ||
              labelToBucketKey.get(resolved.label.toLowerCase()))) ||
          null;

        if (matchedSysKey) {
          bucketKey = matchedSysKey;
        } else {
          bucketKey = resolved.key;
          fallbackLabel = resolved.label;
          fallbackIsSystem = resolved.isSystem;
        }
      }

      let b = buckets.get(bucketKey);
      if (!b) {
        b = {
          key: bucketKey,
          label: fallbackLabel || bucketKey,
          sourceIp: fallbackSourceIp,
          isSystem: fallbackIsSystem,
          isRunningApp: false,
          ruleProcessName: null,
          exePath: c.processPath || "",
          systemProcessCount: 0,
          memoryBytes: 0,
          childNames: [],
          rawProcessCounts: new Map(),
          connections: [],
          proxyCount: 0,
          directCount: 0,
          rejectCount: 0,
          downRate: 0,
          upRate: 0,
          totalBytes: 0,
          proxyBytes: 0,
          highRateProxyBytes: 0,
          hostSet: new Set(),
          outboundCounts: new Map(),
        };
        buckets.set(bucketKey, b);
      }

      b.connections.push(c);
      if (isRealUserProcess(c.process)) {
        const pname = c.process.trim();
        b.rawProcessCounts.set(pname, (b.rawProcessCounts.get(pname) || 0) + 1);
      }
      if (!b.exePath && c.processPath) {
        b.exePath = c.processPath;
      }

      const outbound = parseOutbound(c.chains);
      if (outbound.isDirect) b.directCount += 1;
      else if (outbound.isReject) b.rejectCount += 1;
      else b.proxyCount += 1;

      const r = rates[c.id];
      if (r) {
        b.downRate += r.down;
        b.upRate += r.up;
      }
      const connBytes = c.download + c.upload;
      b.totalBytes += connBytes;
      if (!outbound.isDirect && !outbound.isReject) {
        b.proxyBytes += connBytes;
        if (isHighRateNode(outbound.nodeLabel)) {
          b.highRateProxyBytes += connBytes;
        }
      }
      if (c.host.trim() && b.hostSet.size < 4) {
        b.hostSet.add(c.host.trim());
      }

      const tone: "proxy" | "direct" | "reject" = outbound.isDirect
        ? "direct"
        : outbound.isReject
          ? "reject"
          : "proxy";
      const outKey = `${tone}:${outbound.nodeLabel}`;
      const existingOut = b.outboundCounts.get(outKey);
      if (existingOut) existingOut.count += 1;
      else b.outboundCounts.set(outKey, { label: outbound.nodeLabel, tone, count: 1 });
    }

    const list: ProcessGroupRow[] = [];
    for (const b of buckets.values()) {
      let best: { label: string; tone: "proxy" | "direct" | "reject" | "idle"; count: number } = {
        label: b.connections.length === 0 ? "暂无活跃连接" : "Direct 本地直连",
        tone: b.connections.length === 0 ? "idle" : "direct",
        count: 0,
      };
      for (const entry of b.outboundCounts.values()) {
        if (entry.count > best.count) best = entry;
      }

      const rawProcesses = Array.from(b.rawProcessCounts.entries())
        .sort((a, bCount) => bCount[1] - a[1])
        .map(([name]) => name);

      const primaryRawProcess = b.ruleProcessName || rawProcesses[0] || null;
      const row: ProcessGroupRow = {
        key: b.key,
        label: b.label,
        primaryRawProcess,
        rawProcesses,
        exePath: b.exePath,
        systemProcessCount: b.systemProcessCount,
        memoryBytes: b.memoryBytes,
        isRunningApp: b.isRunningApp,
        sourceIp: b.sourceIp,
        isRealProcess: !b.isSystem && Boolean(primaryRawProcess),
        connections: b.connections,
        proxyCount: b.proxyCount,
        directCount: b.directCount,
        rejectCount: b.rejectCount,
        downRate: b.downRate,
        upRate: b.upRate,
        totalBytes: b.totalBytes,
        proxyBytes: b.proxyBytes,
        hasHighRateProxy: b.highRateProxyBytes >= LARGE_PROXY_CONN_BYTES,
        topHosts: Array.from(b.hostSet),
        primaryOutbound: { label: best.label, tone: best.tone },
      };

      if (q) {
        const hitApp =
          row.label.toLowerCase().includes(q) ||
          (row.primaryRawProcess || "").toLowerCase().includes(q) ||
          row.exePath.toLowerCase().includes(q) ||
          (row.sourceIp || "").toLowerCase().includes(q) ||
          b.childNames.some((n) => n.toLowerCase().includes(q)) ||
          row.connections.some((c) => matchesConnectionSearch(c, q));
        if (!hitApp) continue;
      }

      list.push(row);
    }

    return list;
  }, [snapshot.connections, systemProcesses, hideNoise, q, rates, isOpenWrt, deviceNameByIp]);

  // Exact sub-tab counts for `processes` tab — strictly derived from `allProcessRows`!
  const procStats = useMemo(() => {
    let connected = 0;
    let proxy = 0;
    let direct = 0;
    let reject = 0;
    for (const g of allProcessRows) {
      if (g.connections.length > 0) connected += 1;
      if (g.proxyCount > 0) proxy += 1;
      if (g.directCount > 0) direct += 1;
      if (g.rejectCount > 0) reject += 1;
    }
    return {
      all: allProcessRows.length,
      connected,
      proxy,
      direct,
      reject,
    };
  }, [allProcessRows]);

  // Filtered & sorted rows for `processes` tab (100% matches procStats!)
  const processGroups = useMemo<ProcessGroupRow[]>(() => {
    const filtered = allProcessRows.filter((g) => {
      if (procFilter === "connected") return g.connections.length > 0;
      if (procFilter === "proxy") return g.proxyCount > 0;
      if (procFilter === "direct") return g.directCount > 0;
      if (procFilter === "reject") return g.rejectCount > 0;
      return true;
    });

    const sorted = [...filtered];
    sorted.sort((a, b) => {
      if (processSortBy === "memory") {
        if (b.memoryBytes !== a.memoryBytes) return b.memoryBytes - a.memoryBytes;
        return b.connections.length - a.connections.length;
      }
      if (processSortBy === "rate") {
        const ra = a.downRate + a.upRate;
        const rb = b.downRate + b.upRate;
        if (rb !== ra) return rb - ra;
      } else if (processSortBy === "traffic") {
        if (b.totalBytes !== a.totalBytes) return b.totalBytes - a.totalBytes;
      }
      // Default: apps with active connections first, then by connection count, then memory
      if (b.connections.length !== a.connections.length) {
        return b.connections.length - a.connections.length;
      }
      if (b.totalBytes !== a.totalBytes) {
        return b.totalBytes - a.totalBytes;
      }
      if (b.memoryBytes !== a.memoryBytes) {
        return b.memoryBytes - a.memoryBytes;
      }
      return a.label.localeCompare(b.label, "zh-CN");
    });

    return sorted;
  }, [allProcessRows, procFilter, processSortBy]);

  // Live-synced detail group for the open App/Device Connections modal
  // Keeps a 0-connection fallback snapshot while open so closing the last connection never closes/zombies the modal
  const selectedProcessDetail = useMemo<ProcessGroupRow | null>(() => {
    if (!selectedProcessKey) {
      selectedProcessFallbackRef.current = null;
      return null;
    }
    const found = allProcessRows.find((g) => g.key === selectedProcessKey);
    if (found) {
      selectedProcessFallbackRef.current = found;
      return found;
    }
    const fallback = selectedProcessFallbackRef.current;
    if (!fallback || fallback.key !== selectedProcessKey) return null;
    return {
      ...fallback,
      connections: [],
      proxyCount: 0,
      directCount: 0,
      rejectCount: 0,
      downRate: 0,
      upRate: 0,
      proxyBytes: 0,
      hasHighRateProxy: false,
      primaryOutbound: { label: "暂无活跃连接", tone: "idle" },
    };
  }, [selectedProcessKey, allProcessRows]);

  const handleCloseGroupConnections = (group: ProcessGroupRow) => {
    const ids = group.connections.map((c) => c.id);
    if (ids.length === 0) return;
    if (onCloseMany) {
      onCloseMany(ids, group.label);
    } else {
      ids.forEach((id) => onCloseOne(id));
    }
  };

  return (
    <div className="workspace-inner">
      {/* Section 1: Connections Top Bar with Normal / Process / Closed Tabs */}
      <section aria-label="连接状态与操作" className="card home-toolbar">
        <div className="home-toolbar-left" style={{ minWidth: 0, maxWidth: "100%", flexWrap: "wrap" }}>
          <SlidingTabs
            activeKey={effectiveTab}
            syncKey={`${activeConnStats.visibleTotal}-${procStats.all}-${closedConnStats.visibleTotal}`}
            role="tablist"
            aria-label="连接视图切换" style={{ maxWidth: "100%", flexWrap: "wrap" }}
            className="seg-tabs"
          >
            <button
              type="button"
              role="tab"
              aria-selected={effectiveTab === "active"}
              className={`seg-btn mono ${effectiveTab === "active" ? "active-blue" : ""}`}
              onClick={() => setTab("active")}
            >
              <span>活跃连接 ({activeConnStats.visibleTotal})</span>
            </button>
            {!isOpenWrt && (
              <button
                type="button"
                role="tab"
                aria-selected={effectiveTab === "processes"}
                className={`seg-btn mono ${effectiveTab === "processes" ? "active-blue" : ""}`}
                onClick={() => setTab("processes")}
              >
                <AppWindow size={14} />
                <span>按进程 ({procStats.all})</span>
              </button>
            )}
            <button
              type="button"
              role="tab"
              aria-selected={effectiveTab === "closed"}
              className={`seg-btn mono ${effectiveTab === "closed" ? "active-blue" : ""}`}
              onClick={() => setTab("closed")}
            >
              <span>已关闭 ({closedConnStats.visibleTotal})</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={effectiveTab === "stats"}
              className={`seg-btn ${effectiveTab === "stats" ? "active-blue" : ""}`}
              onClick={() => setTab("stats")}
            >
              <span>流量统计</span>
            </button>
          </SlidingTabs>

          <div className="rate-inline">
            <span
              style={{
                color: "var(--download)",
                display: "inline-flex",
                alignItems: "center",
                gap: 3,
              }}
            >
              <ArrowDown size={15} />
              <span>{formatRate(traffic.down, true)}</span>
            </span>
            <span style={{ color: "var(--text-muted)", opacity: 0.45 }}>·</span>
            <span
              style={{
                color: "var(--upload)",
                display: "inline-flex",
                alignItems: "center",
                gap: 3,
              }}
            >
              <ArrowUp size={15} />
              <span>{formatRate(traffic.up, true)}</span>
            </span>
          </div>
        </div>

        {effectiveTab !== "stats" && <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <button
            type="button"
            className="btn btn-secondary"
            onClick={onTogglePause}
          >
            {paused ? (
              <Play size={15} style={{ color: "var(--success)" }} />
            ) : (
              <Pause size={15} style={{ color: "var(--text-sub)" }} />
            )}
            <span>{paused ? "继续刷新" : "暂停刷新"}</span>
          </button>

          <button
            type="button"
            className="btn btn-soft-danger"
            disabled={snapshot.connections.length === 0}
            onClick={onRequestCloseAll}
          >
            <X size={15} />
            <span>全部断开</span>
          </button>
        </div>}
      </section>

      {/* Section 2: Filter Bar + Table (Either Grouped Process List OR Flat Connections Table) */}
      {effectiveTab === "stats" ? (
        <TrafficStatsView
          apps={systemProcesses}
          devices={deviceNameByIp}
          router={isOpenWrt}
          windowVisible={windowVisible}
          onToast={onToast}
        />
      ) : (
      <section aria-label="连接列表" className="card" style={{ overflow: "hidden" }}>
        {!isOpenWrt &&
          coreRunning &&
          !systemProxyEnabled &&
          !tunEnabled &&
          snapshot.connections.length === 0 && (
            <div className="conn-inactive-banner" role="status">
              <div className="conn-inactive-banner-left">
                <AlertCircle size={15} style={{ flexShrink: 0 }} />
                <span>
                  当前「系统代理」与「TUN 模式」均未开启，本机应用流量暂未经过 Mio（本地端口{" "}
                  <code className="mono">127.0.0.1:{mixedPort}</code>）。
                </span>
              </div>
              {onGoHome && (
                <button
                  type="button"
                  className="btn btn-secondary btn-xs"
                  onClick={onGoHome}
                >
                  <span>前往首页开启</span>
                  <ArrowRight size={12} />
                </button>
              )}
            </div>
          )}

        <div className="conn-filter-bar">
          <div className="conn-filter-left">
            {effectiveTab === "processes" ? (
              <SlidingTabs
                key="proc-filter"
                activeKey={procFilter}
                syncKey={`${procStats.all}-${procStats.connected}-${procStats.proxy}-${procStats.direct}-${procStats.reject}`}
                className="seg-tabs"
                role="group"
                aria-label="进程或设备筛选"
              >
                <button
                  type="button"
                  className={`seg-btn compact mono ${procFilter === "all" ? "active-white" : ""}`}
                  onClick={() => setProcFilter("all")}
                >
                  {isOpenWrt ? `全部设备 (${procStats.all})` : `全部应用 (${procStats.all})`}
                </button>
                {!isOpenWrt && (
                  <button
                    type="button"
                    className={`seg-btn compact mono ${procFilter === "connected" ? "active-white" : ""}`}
                    onClick={() => setProcFilter("connected")}
                  >
                    有连接 ({procStats.connected})
                  </button>
                )}
                <button
                  type="button"
                  className={`seg-btn compact mono ${procFilter === "proxy" ? "active-blue" : ""}`}
                  onClick={() => setProcFilter("proxy")}
                >
                  含代理 ({procStats.proxy})
                </button>
                <button
                  type="button"
                  className={`seg-btn compact mono ${procFilter === "direct" ? "active-white" : ""}`}
                  onClick={() => setProcFilter("direct")}
                >
                  含直连 ({procStats.direct})
                </button>
                {(procStats.reject > 0 || procFilter === "reject") && (
                  <button
                    type="button"
                    className={`seg-btn compact mono ${procFilter === "reject" ? "active-white" : ""}`}
                    onClick={() => setProcFilter("reject")}
                  >
                    含拦截 ({procStats.reject})
                  </button>
                )}
              </SlidingTabs>
            ) : (
              <SlidingTabs
                key="conn-filter"
                activeKey={routeFilter}
                syncKey={`${currentConnStats.visibleTotal}-${currentConnStats.proxy}-${currentConnStats.direct}-${currentConnStats.reject}`}
                className="seg-tabs"
                role="group"
                aria-label="流量类型筛选"
              >
                <button
                  type="button"
                  className={`seg-btn compact mono ${routeFilter === "all" ? "active-white" : ""}`}
                  onClick={() => setRouteFilter("all")}
                >
                  全部 ({currentConnStats.visibleTotal})
                </button>
                <button
                  type="button"
                  className={`seg-btn compact mono ${routeFilter === "proxy" ? "active-blue" : ""}`}
                  onClick={() => setRouteFilter("proxy")}
                >
                  仅代理 ({currentConnStats.proxy})
                </button>
                <button
                  type="button"
                  className={`seg-btn compact mono ${routeFilter === "direct" ? "active-white" : ""}`}
                  onClick={() => setRouteFilter("direct")}
                >
                  仅直连 ({currentConnStats.direct})
                </button>
                {(currentConnStats.reject > 0 || routeFilter === "reject") && (
                  <button
                    type="button"
                    className={`seg-btn compact mono ${routeFilter === "reject" ? "active-white" : ""}`}
                    onClick={() => setRouteFilter("reject")}
                  >
                    已拦截 ({currentConnStats.reject})
                  </button>
                )}
              </SlidingTabs>
            )}

            {(() => {
              const noiseCount =
                effectiveTab === "closed"
                  ? closedConnStats.noise
                  : activeConnStats.noise;
              return (
                <button
                  type="button"
                  className={`conn-noise-btn ${hideNoise ? "active" : ""}`}
                  onClick={() => setHideNoise((v) => !v)}
                  title="仅过滤 Mihomo 内核自身连接、DNS/NTP/mDNS 底层包及局域网广播（不会隐藏任何真实应用连接）"
                >
                  <Filter size={13} />
                  <span>
                    {hideNoise
                      ? noiseCount > 0
                        ? `已过滤 ${noiseCount} 条底层连接`
                        : "过滤底层噪音"
                      : noiseCount > 0
                        ? `含 ${noiseCount} 条底层连接`
                        : "显示全部底层连接"}
                  </span>
                </button>
              );
            })()}
          </div>

          <div className="conn-filter-right">
            <span className="conn-sort-label">排序</span>
            {effectiveTab === "processes" ? (
              <SlidingTabs
                key="proc-sort"
                activeKey={processSortBy}
                className="seg-tabs"
                role="group"
                aria-label="进程排序方式"
              >
                <button
                  type="button"
                  className={`seg-btn compact ${processSortBy === "count" ? "active-white" : ""}`}
                  onClick={() => setProcessSortBy("count")}
                >
                  连接数
                </button>
                <button
                  type="button"
                  className={`seg-btn compact ${processSortBy === "rate" ? "active-white" : ""}`}
                  onClick={() => setProcessSortBy("rate")}
                >
                  速率
                </button>
                <button
                  type="button"
                  className={`seg-btn compact ${processSortBy === "traffic" ? "active-white" : ""}`}
                  onClick={() => setProcessSortBy("traffic")}
                >
                  流量
                </button>
                {!isOpenWrt && (
                  <button
                    type="button"
                    className={`seg-btn compact ${processSortBy === "memory" ? "active-white" : ""}`}
                    onClick={() => setProcessSortBy("memory")}
                  >
                    内存
                  </button>
                )}
              </SlidingTabs>
            ) : (
              <SlidingTabs
                key="conn-sort"
                activeKey={effectiveSortBy}
                syncKey={effectiveTab}
                className="seg-tabs"
                role="group"
                aria-label="连接排序方式"
              >
                <button
                  type="button"
                  className={`seg-btn compact ${effectiveSortBy === "newest" ? "active-white" : ""}`}
                  onClick={() => setSortBy("newest")}
                >
                  最新
                </button>
                {effectiveTab === "active" && (
                  <button
                    type="button"
                    className={`seg-btn compact ${effectiveSortBy === "rate" ? "active-white" : ""}`}
                    onClick={() => setSortBy("rate")}
                  >
                    速率
                  </button>
                )}
                <button
                  type="button"
                  className={`seg-btn compact ${effectiveSortBy === "traffic" ? "active-white" : ""}`}
                  onClick={() => setSortBy("traffic")}
                >
                  流量
                </button>
              </SlidingTabs>
            )}
          </div>
        </div>

        {/* Grouped Process Table (Desktop Only) */}
        {effectiveTab === "processes" ? (
          <div className="table-scroll tall">
            <table className="data-table process-table">
              <thead>
                <tr>
                  <th>运行中的应用 / 进程</th>
                  <th style={{ width: 126 }}>活跃连接</th>
                  <th style={{ width: 148 }}>主要出站</th>
                  <th style={{ width: 96, textAlign: "right" }}>实时速率</th>
                  <th style={{ width: 108, textAlign: "right" }}>流量 / 内存</th>
                  <th style={{ textAlign: "right", width: 124 }}>操作</th>
                </tr>
              </thead>
              <tbody>
                {processGroups.length === 0 ? (
                  <tr>
                    <td
                      colSpan={6}
                      style={{
                        textAlign: "center",
                        padding: "40px 16px",
                        color: "var(--text-sub)",
                        fontSize: 13,
                      }}
                    >
                      <div>
                        {allProcessRows.length === 0
                          ? isOpenWrt
                            ? "当前暂无活跃的局域网设备连接"
                            : "当前未检测到运行中的桌面应用进程"
                          : "当前筛选条件下没有匹配的应用记录"}
                      </div>
                      {hideNoise && activeConnStats.noise > 0 && (
                        <button
                          type="button"
                          className="text-link"
                          style={{ marginTop: 8 }}
                          onClick={() => {
                            setHideNoise(false);
                            setProcFilter("all");
                          }}
                        >
                          显示被过滤的 {activeConnStats.noise} 条底层连接
                        </button>
                      )}
                    </td>
                  </tr>
                ) : (
                  processGroups.map((group) => {
                    const suggestProxy =
                      group.connections.length === 0 ||
                      (group.proxyCount === 0 && group.directCount > 0);
                    const mixedRoute = group.proxyCount > 0 && group.directCount > 0;
                    const subProcBadgeCount = Math.max(
                      group.systemProcessCount,
                      group.rawProcesses.length
                    );
                    const subInfoText =
                      group.topHosts.length > 0
                        ? group.topHosts.join(" · ")
                        : group.primaryRawProcess || "";
                    const subInfoTitle =
                      group.topHosts.length > 0
                        ? group.topHosts.join(" · ")
                        : group.exePath || group.primaryRawProcess || "";

                    return (
                      <tr
                        key={group.key}
                        className="clickable-row"
                        onClick={() => {
                          selectedProcessFallbackRef.current = group;
                          setSelectedProcessKey(group.key);
                        }}
                        title="点击查看该应用的活跃连接明细"
                      >
                        <td>
                          <div className="process-cell-main">
                            <div className="process-cell-title-row">
                              <span
                                className="process-icon-badge"
                                aria-hidden="true"
                              >
                                {isOpenWrt && group.sourceIp ? (
                                  <MonitorSmartphone size={14} />
                                ) : (
                                  <AppIcon
                                    app={apps.get(group.key)}
                                    fallbackKey={group.primaryRawProcess || group.label}
                                    size={18}
                                  />
                                )}
                              </span>
                              <span className="process-cell-name">
                                {group.label}
                              </span>
                              {!isOpenWrt && subProcBadgeCount > 1 && (
                                <span
                                  className="tag-square badge-neutral mono"
                                  style={{ fontSize: 10 }}
                                  title={
                                    group.rawProcesses.length > 0
                                      ? `已合并子进程：${group.rawProcesses.join("、")}`
                                      : `当前系统内共 ${subProcBadgeCount} 个相关进程`
                                  }
                                >
                                  {subProcBadgeCount} 进程
                                </span>
                              )}
                              {!isOpenWrt && !group.isRealProcess && (
                                <span className="tag-square badge-neutral" style={{ fontSize: 10 }}>
                                  系统
                                </span>
                              )}
                              {group.proxyBytes >= LARGE_PROXY_PROC_BYTES && (
                                <span
                                  className="tag-square badge-warning"
                                  style={{ fontSize: 10 }}
                                  title={`该应用当前走代理累计流量达 ${formatBytes(group.proxyBytes)}${group.hasHighRateProxy ? "（含高倍率节点）" : ""}。若是驱动/大文件更新，建议点开明细为具体下载域名添加 DIRECT 规则。`}
                                >
                                  {group.hasHighRateProxy ? "高倍大流量" : "代理大流量"}
                                </span>
                              )}
                            </div>
                            {subInfoText && (
                              <span className="mono process-hosts-preview" title={subInfoTitle}>
                                {subInfoText}
                              </span>
                            )}
                          </div>
                        </td>

                        <td>
                          {group.connections.length > 0 ? (
                            <div style={{ display: "flex", flexDirection: "column", gap: 3 }}>
                              <span
                                className="mono"
                                style={{ fontSize: 13, fontWeight: 600, color: "var(--text)" }}
                              >
                                {group.connections.length} 条连接
                              </span>
                              <div
                                style={{
                                  display: "flex",
                                  alignItems: "center",
                                  gap: 6,
                                  fontSize: 11,
                                }}
                              >
                                {group.proxyCount > 0 && (
                                  <span style={{ color: "var(--primary)" }}>
                                    代理 {group.proxyCount}
                                  </span>
                                )}
                                {group.directCount > 0 && (
                                  <span style={{ color: "var(--success-fg)" }}>
                                    直连 {group.directCount}
                                  </span>
                                )}
                                {group.rejectCount > 0 && (
                                  <span style={{ color: "var(--error-fg)" }}>
                                    拦截 {group.rejectCount}
                                  </span>
                                )}
                              </div>
                            </div>
                          ) : (
                            <span style={{ fontSize: 12, color: "var(--text-muted)", whiteSpace:"nowrap" }}>
                              无活跃连接
                            </span>
                          )}
                        </td>

                        <td>
                          {group.connections.length > 0 ? (
                            <div className="conn-outbound-cell">
                              <span
                                className="conn-node-name"
                                style={{
                                  color:
                                    group.primaryOutbound.tone === "direct"
                                      ? "var(--success-fg)"
                                      : group.primaryOutbound.tone === "reject"
                                        ? "var(--error-fg)"
                                        : "var(--primary)",
                                }}
                              >
                                {group.primaryOutbound.label}
                              </span>
                              {mixedRoute && (
                                <span className="conn-chain-path">
                                  含代理与直连混合出站
                                </span>
                              )}
                            </div>
                          ) : (
                            <span style={{ fontSize: 12, color: "var(--text-muted)" }}>—</span>
                          )}
                        </td>

                        <td
                          className="mono"
                          style={{ fontSize: 11, whiteSpace: "nowrap", textAlign: "right" }}
                        >
                          {group.connections.length > 0 ? (
                            <div style={{ display: "flex", flexDirection: "column", alignItems: "flex-end" }}>
                              <span style={{ color: "var(--download)" }}>
                                ↓ {formatRate(group.downRate, true)}
                              </span>
                              <span style={{ color: "var(--upload)" }}>
                                ↑ {formatRate(group.upRate, true)}
                              </span>
                            </div>
                          ) : (
                            <span style={{ color: "var(--text-muted)" }}>—</span>
                          )}
                        </td>

                        <td
                          className="mono"
                          style={{
                            fontSize: 11.5,
                            color: "var(--text)",
                            whiteSpace: "nowrap",
                            textAlign: "right",
                          }}
                        >
                          <div style={{ display: "flex", flexDirection: "column", alignItems: "flex-end", gap: 2 }}>
                            <span>
                              {group.totalBytes > 0 ? formatBytes(group.totalBytes) : "0 B"}
                            </span>
                            {!isOpenWrt && group.memoryBytes > 0 && (
                              <span style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                                内存 {formatBytes(group.memoryBytes)}
                              </span>
                            )}
                          </div>
                        </td>

                        <td
                          style={{ textAlign: "right" }}
                          onClick={(e) => e.stopPropagation()}
                        >
                          <div className="conn-row-actions">
                            {!isOpenWrt &&
                              group.isRealProcess &&
                              group.primaryRawProcess &&
                              onQuickCreateProcessRule && (
                                <button
                                  type="button"
                                  className="btn btn-tint btn-xs"
                                  title={`为进程 ${group.primaryRawProcess} 快捷新增分流规则`}
                                  aria-label={`为应用 ${group.label} 快捷新增规则`}
                                  onClick={() =>
                                    onQuickCreateProcessRule(
                                      group.primaryRawProcess!,
                                      suggestProxy
                                    )
                                  }
                                >
                                  <Plus size={12} />
                                  <span>规则</span>
                                </button>
                              )}

                            {isOpenWrt &&
                              group.sourceIp &&
                              onQuickSetDevicePolicy && (
                                <button
                                  type="button"
                                  className="btn btn-tint btn-xs"
                                  title={`设置设备 ${group.label} 的分流策略`}
                                  aria-label={`设置设备 ${group.label} 策略`}
                                  onClick={() => onQuickSetDevicePolicy(group.sourceIp!)}
                                >
                                  <Plus size={12} />
                                  <span>策略</span>
                                </button>
                              )}

                            {group.connections.length > 0 && (
                              <button
                                type="button"
                                className="win-btn close"
                                title={`断开 ${group.label} 全部 ${group.connections.length} 条连接`}
                                aria-label={`断开 ${group.label} 全部连接`}
                                onClick={() => handleCloseGroupConnections(group)}
                              >
                                <X size={14} />
                              </button>
                            )}
                          </div>
                        </td>
                      </tr>
                    );
                  })
                )}
              </tbody>
            </table>
          </div>
        ) : (
          /* Normal Active / Closed Connections Table */
          <div className="table-scroll tall">
            <table className="data-table">
              <thead>
                <tr>
                  <th>{isOpenWrt ? "目标主机 / 来源设备" : "目标主机 / 进程"}</th>
                  <th>协议</th>
                  <th>匹配规则</th>
                  <th>节点 / 出站链路</th>
                  {effectiveTab !== "closed" && <th style={{ textAlign: "right" }}>实时速率</th>}
                  <th style={{ textAlign: "right" }}>流量</th>
                  <th style={{ textAlign: "right" }}>时长</th>
                  <th style={{ textAlign: "right" }}>操作</th>
                </tr>
              </thead>
              <tbody>
                {rows.length === 0 ? (
                  <tr>
                    <td
                      colSpan={effectiveTab === "closed" ? 7 : 8}
                      style={{
                        textAlign: "center",
                        padding: "40px 16px",
                        color: "var(--text-sub)",
                        fontSize: 13,
                      }}
                    >
                      <div>
                        {activeBaseList.length === 0
                          ? effectiveTab === "active"
                            ? "当前暂无活跃连接"
                            : "暂无已关闭的历史连接记录"
                          : "当前筛选条件下没有匹配的连接"}
                      </div>
                      {hideNoise &&
                        (currentConnStats.searchMatchedNoise > 0 ||
                          currentConnStats.noise > 0) && (
                          <button
                            type="button"
                            className="text-link"
                            style={{ marginTop: 8 }}
                            onClick={() => {
                              setHideNoise(false);
                              setRouteFilter("all");
                            }}
                          >
                            {q && currentConnStats.searchMatchedNoise > 0
                              ? `另有 ${currentConnStats.searchMatchedNoise} 条符合搜索的底层直连被过滤 · 点此显示`
                              : `显示被过滤的 ${currentConnStats.noise} 条底层直连记录`}
                          </button>
                        )}
                    </td>
                  </tr>
                ) : (
                  rows.map((c) => {
                    const outbound = parseOutbound(c.chains);
                    const ruleText = c.rulePayload
                      ? `${c.rule},${c.rulePayload}`
                      : c.rule || "MATCH";
                    const r = rates[c.id] || { down: 0, up: 0 };
                    const endpoint = formatHostPort(c.host, c.dstPort);
                    const totalBytes = c.download + c.upload;
                    const isProxyConn = !outbound.isDirect && !outbound.isReject;
                    const isHighRateConn = isProxyConn && isHighRateNode(outbound.nodeLabel);
                    const isHeavyProxy = isProxyConn && totalBytes >= LARGE_PROXY_CONN_BYTES;

                    return (
                      <tr key={`${c.id}-${c.start}`}>
                        <td>
                          <div
                            style={{ display: "flex", flexDirection: "column", gap: 2 }}
                            title={`${endpoint}${c.process ? ` (${c.process})` : ""}`}
                          >
                            <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0 }}>
                              <span
                                className="mono conn-cell-host"
                                style={{ fontSize: 13, fontWeight: 500, color: "var(--text)" }}
                              >
                                {endpoint}
                              </span>
                              {isHeavyProxy && (
                                <>
                                  <span
                                    className="tag-square badge-warning"
                                    style={{ fontSize: 10, flexShrink: 0 }}
                                    title={`该连接通过代理传输 ${formatBytes(totalBytes)}${isHighRateConn ? "（当前命中高倍率节点）" : ""}，若为下载/更新 CDN 建议改用直连`}
                                  >
                                    {isHighRateConn ? "高倍大流量" : "代理大流量"}
                                  </span>
                                  {onQuickCreateRule && c.host.trim() && !isIpLiteral(c.host) && (
                                    <button
                                      type="button"
                                      className="btn btn-tint btn-xs"
                                      style={{ flexShrink: 0 }}
                                      title={`为 ${c.host} 快速创建 DIRECT 直连规则`}
                                      onClick={(e) => {
                                        e.stopPropagation();
                                        onQuickCreateRule(c.host, false);
                                      }}
                                    >
                                      改直连
                                    </button>
                                  )}
                                </>
                              )}
                            </div>
                            <span
                              className="conn-cell-host"
                              style={{ fontSize: 11, color: "var(--text-sub)" }}
                            >
                              {formatProcessLabel(c, runtimeMode, deviceNameByIp)}
                            </span>
                          </div>
                        </td>

                        <td>
                          <span
                            className={`tag-square mono ${
                              c.network === "UDP" ? "badge-warning" : "badge-neutral"
                            }`}
                          >
                            {c.network || "TCP"}
                          </span>
                        </td>

                        <td>
                          <span className="mono conn-cell-rule" title={ruleText}>
                            {ruleText}
                          </span>
                        </td>

                        <td>
                          <div className="conn-outbound-cell" title={outbound.fullText}>
                            <span
                              className="conn-node-name"
                              style={{
                                color: outbound.isDirect
                                  ? "var(--success-fg)"
                                  : outbound.isReject
                                    ? "var(--error-fg)"
                                    : "var(--primary)",
                              }}
                            >
                              {outbound.nodeLabel}
                            </span>
                            {outbound.groupPath && (
                              <span className="conn-chain-path">{outbound.groupPath}</span>
                            )}
                          </div>
                        </td>

                        {effectiveTab !== "closed" && (
                          <td
                            className="mono"
                            style={{ fontSize: 11, whiteSpace: "nowrap", textAlign: "right" }}
                          >
                            <div
                              style={{
                                display: "flex",
                                flexDirection: "column",
                                alignItems: "flex-end",
                              }}
                            >
                              <span style={{ color: "var(--download)" }}>
                                ↓ {formatRate(r.down, true)}
                              </span>
                              <span style={{ color: "var(--upload)" }}>
                                ↑ {formatRate(r.up, true)}
                              </span>
                            </div>
                          </td>
                        )}

                        <td
                          className="mono"
                          style={{
                            fontSize: 11,
                            color: "var(--text)",
                            whiteSpace: "nowrap",
                            textAlign: "right",
                          }}
                        >
                          {formatBytes(c.download + c.upload)}
                        </td>

                        <td
                          className="mono"
                          style={{
                            fontSize: 11,
                            color: "var(--text-sub)",
                            whiteSpace: "nowrap",
                            textAlign: "right",
                          }}
                        >
                          {formatDuration(
                            c.start,
                            effectiveTab === "closed"
                              ? (c as ClosedConnectionItem).closedAt
                              : undefined
                          )}
                        </td>

                        <td style={{ textAlign: "right" }}>
                          <div className="conn-row-actions">
                            <button
                              type="button"
                              className="win-btn"
                              title="查看路由链路流水线"
                              aria-label="查看路由链路流水线"
                              onClick={(e) => {
                                e.stopPropagation();
                                setPipelineConn(c);
                              }}
                            >
                              <GitFork size={14} />
                            </button>
                            {(() => {
                              const hasHost = Boolean(onQuickCreateRule && c.host.trim());
                              const hasProcess = Boolean(
                                !isOpenWrt &&
                                  onQuickCreateProcessRule &&
                                  isRealUserProcess(c.process)
                              );
                              const hasDevice = Boolean(
                                isOpenWrt &&
                                  onQuickSetDevicePolicy &&
                                  isRealLanSourceIp(c.sourceIp)
                              );
                              const optionCount =
                                (hasHost ? 1 : 0) + (hasProcess ? 1 : 0) + (hasDevice ? 1 : 0);
                              if (optionCount === 0) return null;

                              const tooltip = hasProcess
                                ? `按域名 (${c.host}) 或进程 (${c.process}) 创建规则`
                                : hasDevice
                                  ? `按域名 (${c.host}) 建规则，或设置设备 (${c.sourceIp}) 策略`
                                  : `为 ${c.host} 快速创建分流规则`;

                              return (
                                <button
                                  type="button"
                                  className="win-btn"
                                  title={tooltip}
                                  aria-label="快捷创建规则"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    if (optionCount === 1) {
                                      if (hasHost) {
                                        onQuickCreateRule!(c.host, outbound.isDirect);
                                      } else if (hasProcess) {
                                        onQuickCreateProcessRule!(c.process, outbound.isDirect);
                                      } else if (hasDevice) {
                                        onQuickSetDevicePolicy!(c.sourceIp!.trim());
                                      }
                                      return;
                                    }
                                    const rect = e.currentTarget.getBoundingClientRect();
                                    const menuWidth = 248;
                                    const menuHeight = 112;
                                    const left = Math.max(
                                      12,
                                      Math.min(
                                        window.innerWidth - menuWidth - 12,
                                        rect.right - menuWidth
                                      )
                                    );
                                    const top =
                                      rect.bottom + menuHeight + 12 > window.innerHeight
                                        ? Math.max(12, rect.top - menuHeight - 6)
                                        : rect.bottom + 6;
                                    setQuickMenu({
                                      conn: c,
                                      currentlyDirect: outbound.isDirect,
                                      x: left,
                                      y: top,
                                    });
                                  }}
                                >
                                  <PlusCircle size={14} />
                                </button>
                              );
                            })()}
                            {effectiveTab === "active" ? (
                              <button
                                type="button"
                                className="win-btn close"
                                title="断开连接"
                                aria-label="断开连接"
                                onClick={() => onCloseOne(c.id)}
                              >
                                <X size={15} />
                              </button>
                            ) : (
                              <span
                                style={{
                                  fontSize: 11,
                                  color: "var(--text-muted)",
                                  paddingLeft: 4,
                                }}
                              >
                                已关闭
                              </span>
                            )}
                          </div>
                        </td>
                      </tr>
                    );
                  })
                )}
              </tbody>
            </table>
          </div>
        )}
      </section>
      )}

      {/* Per-Connection Route Pipeline Modal */}
      <Modal
        open={Boolean(pipelineConn)}
        title="连接路由链路流水线"
        subtitle={
          pipelineConn
            ? `${formatHostPort(pipelineConn.host, pipelineConn.dstPort)} · ${(pipelineConn.network || "TCP").toUpperCase()}${pipelineConn.connType ? ` (${pipelineConn.connType})` : ""}`
            : undefined
        }
        icon={<GitFork size={16} />}
        size="wide"
        onClose={() => setPipelineConn(null)}
        footer={
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => setPipelineConn(null)}
          >
            关闭
          </button>
        }
      >
        {pipelineConn && (
          <RoutePipeline
            stages={buildConnectionPipelineStages(pipelineConn, {
              deviceLabel:
                pipelineConn.sourceIp && deviceNameByIp?.[pipelineConn.sourceIp]
                  ? `${deviceNameByIp[pipelineConn.sourceIp]} (${pipelineConn.sourceIp})`
                  : undefined,
              isOpenWrt,
              groupNames: proxyGroupNames,
            })}
            note={
              pipelineConn.processPath
                ? `进程路径：${pipelineConn.processPath}`
                : pipelineConn.sourceIp
                  ? `来源地址：${pipelineConn.sourceIp}`
                  : undefined
            }
            onProbeNode={
              coreRunning && onProbeNode
                ? (nodeName) => {
                    setPipelineConn(null);
                    onProbeNode(nodeName);
                  }
                : undefined
            }
            actions={
              onQuickCreateRule && pipelineConn.host.trim() ? (
                <button
                  type="button"
                  className="btn btn-tint btn-xs"
                  onClick={() => {
                    const out = parseOutbound(pipelineConn.chains);
                    const host = pipelineConn.host.trim();
                    setPipelineConn(null);
                    onQuickCreateRule(host, out.isDirect);
                  }}
                >
                  <PlusCircle size={12} />
                  <span>
                    {isIpLiteral(pipelineConn.host) ? "为该 IP 建规则" : "为该域名建规则"}
                  </span>
                </button>
              ) : undefined
            }
          />
        )}
      </Modal>

      {/* Process / Device Connections Detail Modal */}
      <Modal
        open={Boolean(selectedProcessDetail)}
        title={
          selectedProcessDetail
            ? `${isOpenWrt && selectedProcessDetail.sourceIp ? "设备连接明细" : "进程连接明细"} · ${selectedProcessDetail.label}`
            : ""
        }
        subtitle={
          selectedProcessDetail
            ? selectedProcessDetail.connections.length > 0
              ? `${selectedProcessDetail.connections.length} 条活跃连接 · ↓ ${formatRate(selectedProcessDetail.downRate, true)} / ↑ ${formatRate(selectedProcessDetail.upRate, true)} · 累计 ${formatBytes(selectedProcessDetail.totalBytes)}`
              : `${selectedProcessDetail.primaryRawProcess ? `进程名：${selectedProcessDetail.primaryRawProcess} · ` : ""}${selectedProcessDetail.memoryBytes > 0 ? `内存 ${formatBytes(selectedProcessDetail.memoryBytes)}` : "当前暂无活跃代理连接"}`
            : undefined
        }
        icon={
          isOpenWrt && selectedProcessDetail?.sourceIp ? (
            <MonitorSmartphone size={16} />
          ) : (
            <AppIcon app={apps.get(selectedProcessDetail?.key ?? "")} size={16} />
          )
        }
        size="wide"
        onClose={() => setSelectedProcessKey(null)}
        leftFooter={
          selectedProcessDetail && (
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              {!isOpenWrt &&
                selectedProcessDetail.isRealProcess &&
                selectedProcessDetail.primaryRawProcess &&
                onQuickCreateProcessRule && (
                  <button
                    type="button"
                    className="btn btn-tint btn-sm"
                    title={`基于进程名 ${selectedProcessDetail.primaryRawProcess} 创建分流规则`}
                    onClick={() => {
                      const proc = selectedProcessDetail.primaryRawProcess!;
                      const suggestProxy =
                        selectedProcessDetail.connections.length === 0 ||
                        (selectedProcessDetail.proxyCount === 0 &&
                          selectedProcessDetail.directCount > 0);
                      setSelectedProcessKey(null);
                      onQuickCreateProcessRule(proc, suggestProxy);
                    }}
                  >
                    <PlusCircle size={14} />
                    <span>按进程建规则</span>
                  </button>
                )}

              {isOpenWrt &&
                selectedProcessDetail.sourceIp &&
                onQuickSetDevicePolicy && (
                  <button
                    type="button"
                    className="btn btn-tint btn-sm"
                    onClick={() => {
                      const ip = selectedProcessDetail.sourceIp!;
                      setSelectedProcessKey(null);
                      onQuickSetDevicePolicy(ip);
                    }}
                  >
                    <MonitorSmartphone size={14} />
                    <span>设置设备分流策略</span>
                  </button>
                )}

              {selectedProcessDetail.connections.length > 0 && (
                <button
                  type="button"
                  className="btn btn-text-danger btn-sm"
                  onClick={() => handleCloseGroupConnections(selectedProcessDetail)}
                >
                  <X size={14} />
                  <span>断开全部 ({selectedProcessDetail.connections.length})</span>
                </button>
              )}
            </div>
          )
        }
        footer={
          <button
            type="button"
            className="btn btn-primary btn-sm"
            onClick={() => setSelectedProcessKey(null)}
          >
            关闭
          </button>
        }
      >
        {!isOpenWrt &&
          selectedProcessDetail &&
          (() => {
            const metaLine = [
              selectedProcessDetail.primaryRawProcess ||
                apps.get(selectedProcessDetail.key)?.ruleProcessName,
              selectedProcessDetail.exePath,
              apps.get(selectedProcessDetail.key)?.pids?.length
                ? "PID " + apps.get(selectedProcessDetail.key)?.pids?.join(", ")
                : "",
            ]
              .filter(Boolean)
              .join(" · ");
            return metaLine ? (
              <div
                className="kpi-sub mono"
                style={{ whiteSpace: "normal", overflowWrap: "anywhere" }}
              >
                {metaLine}
              </div>
            ) : null;
          })()}
        {selectedProcessDetail && selectedProcessDetail.connections.length === 0 ? (
          <div className="empty-state-box" style={{ padding: "28px 16px" }}>
            <div style={{ fontSize: 13.5, fontWeight: 500, color: "var(--text)" }}>
              {isOpenWrt && selectedProcessDetail.sourceIp
                ? "该设备当前已无活跃连接"
                : "该应用正在运行，当前暂无经过代理内核的活跃连接"}
            </div>
            <div style={{ fontSize: 12, color: "var(--text-sub)" }}>
              你可以直接点击左下角「按进程建规则」，提前为该应用指定直连或专属代理分组。
            </div>
          </div>
        ) : (
          selectedProcessDetail && (
            <div className="modal-conn-table-wrap">
              <table className="data-table">
                <thead>
                  <tr>
                    <th>目标主机</th>
                    <th>协议</th>
                    <th>匹配规则</th>
                    <th>节点 / 出站</th>
                    <th style={{ textAlign: "right" }}>实时速率</th>
                    <th style={{ textAlign: "right" }}>流量</th>
                    <th style={{ textAlign: "right" }}>时长</th>
                    <th style={{ textAlign: "right" }}>操作</th>
                  </tr>
                </thead>
                <tbody>
                  {selectedProcessDetail.connections.map((c) => {
                    const outbound = parseOutbound(c.chains);
                    const ruleText = c.rulePayload
                      ? `${c.rule},${c.rulePayload}`
                      : c.rule || "MATCH";
                    const r = rates[c.id] || { down: 0, up: 0 };
                    const endpoint = formatHostPort(c.host, c.dstPort);
                    const totalBytes = c.download + c.upload;
                    const isProxyConn = !outbound.isDirect && !outbound.isReject;
                    const isHighRateConn = isProxyConn && isHighRateNode(outbound.nodeLabel);
                    const isHeavyProxy = isProxyConn && totalBytes >= LARGE_PROXY_CONN_BYTES;

                    return (
                      <tr key={`${c.id}-${c.start}`}>
                        <td>
                          <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                            <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0, flexWrap: "wrap" }}>
                              <span
                                className="mono conn-cell-host"
                                style={{ fontSize: 12.5, fontWeight: 500, color: "var(--text)" }}
                                title={endpoint}
                              >
                                {endpoint}
                              </span>
                              {isHeavyProxy && (
                                <>
                                  <span
                                    className="tag-square badge-warning"
                                    style={{ fontSize: 10, flexShrink: 0 }}
                                    title={`该连接通过代理传输 ${formatBytes(totalBytes)}${isHighRateConn ? "（当前命中高倍率节点）" : ""}，若为下载/更新 CDN 建议改用直连`}
                                  >
                                    {isHighRateConn ? "高倍大流量" : "代理大流量"}
                                  </span>
                                  {onQuickCreateRule && c.host.trim() && !isIpLiteral(c.host) && (
                                    <button
                                      type="button"
                                      className="btn btn-tint btn-xs"
                                      style={{ flexShrink: 0 }}
                                      title={`为 ${c.host} 快速创建 DIRECT 直连规则`}
                                      onClick={() => {
                                        setSelectedProcessKey(null);
                                        onQuickCreateRule(c.host, false);
                                      }}
                                    >
                                      改直连
                                    </button>
                                  )}
                                </>
                              )}
                            </div>
                            {!isOpenWrt &&
                              selectedProcessDetail.rawProcesses.length > 1 &&
                              c.process.trim() && (
                                <span
                                  className="mono"
                                  style={{ fontSize: 10.5, color: "var(--text-muted)" }}
                                >
                                  {c.process}
                                </span>
                              )}
                          </div>
                        </td>
                        <td>
                          <span
                            className={`tag-square mono ${
                              c.network === "UDP" ? "badge-warning" : "badge-neutral"
                            }`}
                          >
                            {c.network || "TCP"}
                          </span>
                        </td>
                        <td>
                          <span className="mono conn-cell-rule" title={ruleText}>
                            {ruleText}
                          </span>
                        </td>
                        <td>
                          <div className="conn-outbound-cell" title={outbound.fullText}>
                            <span
                              className="conn-node-name"
                              style={{
                                color: outbound.isDirect
                                  ? "var(--success-fg)"
                                  : outbound.isReject
                                    ? "var(--error-fg)"
                                    : "var(--primary)",
                              }}
                            >
                              {outbound.nodeLabel}
                            </span>
                            {outbound.groupPath && (
                              <span className="conn-chain-path">{outbound.groupPath}</span>
                            )}
                          </div>
                        </td>
                        <td
                          className="mono"
                          style={{ fontSize: 11, whiteSpace: "nowrap", textAlign: "right" }}
                        >
                          <div
                            style={{
                              display: "flex",
                              flexDirection: "column",
                              alignItems: "flex-end",
                            }}
                          >
                            <span style={{ color: "var(--download)" }}>
                              ↓ {formatRate(r.down, true)}
                            </span>
                            <span style={{ color: "var(--upload)" }}>
                              ↑ {formatRate(r.up, true)}
                            </span>
                          </div>
                        </td>
                        <td
                          className="mono"
                          style={{
                            fontSize: 11,
                            color: "var(--text)",
                            whiteSpace: "nowrap",
                            textAlign: "right",
                          }}
                        >
                          {formatBytes(c.download + c.upload)}
                        </td>
                        <td
                          className="mono"
                          style={{
                            fontSize: 11,
                            color: "var(--text-sub)",
                            whiteSpace: "nowrap",
                            textAlign: "right",
                          }}
                        >
                          {formatDuration(c.start)}
                        </td>
                        <td style={{ textAlign: "right" }}>
                          <div className="conn-row-actions">
                            <button
                              type="button"
                              className="win-btn"
                              title="查看路由链路流水线"
                              aria-label="查看路由链路流水线"
                              onClick={() => {
                                setSelectedProcessKey(null);
                                setPipelineConn(c);
                              }}
                            >
                              <GitFork size={13.5} />
                            </button>
                            {onQuickCreateRule && c.host.trim() && (
                              <button
                                type="button"
                                className="win-btn"
                                title={`为域名 ${c.host} 快速创建分流规则`}
                                aria-label={`为 ${c.host} 建规则`}
                                onClick={() => {
                                  setSelectedProcessKey(null);
                                  onQuickCreateRule(c.host, outbound.isDirect);
                                }}
                              >
                                <PlusCircle size={13.5} />
                              </button>
                            )}
                            <button
                              type="button"
                              className="win-btn close"
                              title="断开此连接"
                              aria-label="断开连接"
                              onClick={() => onCloseOne(c.id)}
                            >
                              <X size={14} />
                            </button>
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )
        )}
      </Modal>

      {/* Quick Create Rule Popover (Domain / Process / Device) */}
      {quickMenu &&
        createPortal(
          <div
            ref={quickMenuRef}
            className="conn-quick-menu"
            role="menu"
            style={{ left: quickMenu.x, top: quickMenu.y }}
          >
            {onQuickCreateRule && quickMenu.conn.host.trim() && (
              <button
                type="button"
                role="menuitem"
                className="conn-quick-item"
                onClick={() => {
                  const target = quickMenu;
                  setQuickMenu(null);
                  onQuickCreateRule(target.conn.host, target.currentlyDirect);
                }}
              >
                <Globe size={14} style={{ color: "var(--primary)", flexShrink: 0 }} />
                <div className="conn-quick-item-text">
                  <span className="conn-quick-item-title">按域名 / IP 建规则</span>
                  <span className="conn-quick-item-sub mono">{quickMenu.conn.host}</span>
                </div>
              </button>
            )}

            {!isOpenWrt &&
              onQuickCreateProcessRule &&
              isRealUserProcess(quickMenu.conn.process) && (
                <button
                  type="button"
                  role="menuitem"
                  className="conn-quick-item"
                  onClick={() => {
                    const target = quickMenu;
                    setQuickMenu(null);
                    onQuickCreateProcessRule(target.conn.process, target.currentlyDirect);
                  }}
                >
                  <AppWindow size={14} style={{ color: "var(--success)", flexShrink: 0 }} />
                  <div className="conn-quick-item-text">
                    <span className="conn-quick-item-title">按进程 / 应用建规则</span>
                    <span className="conn-quick-item-sub mono">
                      PROCESS-NAME · {quickMenu.conn.process}
                    </span>
                  </div>
                </button>
              )}

            {isOpenWrt &&
              onQuickSetDevicePolicy &&
              isRealLanSourceIp(quickMenu.conn.sourceIp) && (
                <button
                  type="button"
                  role="menuitem"
                  className="conn-quick-item"
                  onClick={() => {
                    const ip = quickMenu.conn.sourceIp!.trim();
                    setQuickMenu(null);
                    onQuickSetDevicePolicy(ip);
                  }}
                >
                  <MonitorSmartphone
                    size={14}
                    style={{ color: "var(--success)", flexShrink: 0 }}
                  />
                  <div className="conn-quick-item-text">
                    <span className="conn-quick-item-title">设置该局域网设备策略</span>
                    <span className="conn-quick-item-sub mono">
                      {deviceNameByIp?.[quickMenu.conn.sourceIp!.trim()]
                        ? `${deviceNameByIp[quickMenu.conn.sourceIp!.trim()]} (${quickMenu.conn.sourceIp!.trim()})`
                        : quickMenu.conn.sourceIp!.trim()}
                    </span>
                  </div>
                </button>
              )}
          </div>,
          document.body
        )}
    </div>
  );
}
