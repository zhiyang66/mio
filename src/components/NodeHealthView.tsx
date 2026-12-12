import { useMemo, useState } from "react";
import {
  Activity,
  CheckCircle2,
  Clock,
  Globe2,
  Loader2,
  RefreshCw,
  Rss,
  ShieldCheck,
  X,
  XCircle,
} from "lucide-react";
import worldData from "../data/worldCountries.json";
import {
  detectNodeGeoRegion,
  getGeoRegionByWorldId,
  projectLonLat,
  WORLD_COUNTRY_NAME_ZH,
  type GeoRegionSpec,
} from "../lib/geoNodes";
import {
  clusterLatencyTier,
  delayBadgeClass,
  getNodeHealthStatus,
  getNodeSourceKey,
  getNodeSourceLabel,
  isPhysicalNode,
  splitNodePrefix,
  tierColor,
  type LatencyTier,
  type NodeHealthStatus,
} from "../lib/proxyNodes";
import { SelectMenu, type SelectOption } from "./SelectMenu";
import { SlidingTabs } from "./SlidingTabs";
import type { ProxiesOverview, ProxyNodeItem, Subscription } from "../types";

interface WorldCountryFeature {
  id: string;
  name: string;
  d: string;
}

const WORLD_COUNTRIES = worldData.countries as WorldCountryFeature[];

type HealthStatus = NodeHealthStatus;
type StatusFilter = "all" | HealthStatus;
type SortMode = "delay" | "status" | "region" | "name";
type MapRegionZoom = "world" | "apac" | "eu" | "americas";

const MAP_ZOOM_PRESETS: Array<{
  id: MapRegionZoom;
  label: string;
  scale: number;
  cx: number;
  cy: number;
}> = [
  { id: "world", label: "全球", scale: 1, cx: 500, cy: 240 },
  { id: "apac", label: "亚太", scale: 2.1, cx: 815, cy: 235 },
  { id: "eu", label: "欧洲", scale: 2.65, cx: 530, cy: 112 },
  { id: "americas", label: "美洲", scale: 1.9, cx: 265, cy: 215 },
];

// Local telemetry anchor in Central China (clean geodesic separation from HK/TW/JP/KR/SG)
const LOCAL_ORIGIN = projectLonLat(106.5, 33.0);

function computeMapViewport(preset: (typeof MAP_ZOOM_PRESETS)[number]) {
  const { scale, cx, cy } = preset;
  if (scale <= 1) return { scale: 1, tx: 0, ty: 0 };
  const minT = -(scale - 1) * 100;
  const rawTx = 50 - (cx / worldData.width) * 100 * scale;
  const rawTy = 50 - (cy / worldData.height) * 100 * scale;
  return {
    scale,
    tx: Math.min(0, Math.max(minT, rawTx)),
    ty: Math.min(0, Math.max(minT, rawTy)),
  };
}

function buildTelemetryArc(x1: number, y1: number, x2: number, y2: number): string {
  const dx = x2 - x1;
  const dy = y2 - y1;
  const dist = Math.hypot(dx, dy);
  const mx = (x1 + x2) / 2;
  const my = (y1 + y2) / 2;
  const lift = Math.min(86, Math.max(16, dist * 0.24));
  const cx = mx - dy * 0.06;
  const cy = Math.max(14, my - lift);
  return `M${x1},${y1} Q${cx.toFixed(1)},${cy.toFixed(1)} ${x2},${y2}`;
}

interface EnrichedHealthNode {
  node: ProxyNodeItem;
  label: string;
  subKey: string | null;
  subLabel: string | null;
  region: GeoRegionSpec | null;
  status: HealthStatus;
  delay: number | null;
}

interface RegionCluster {
  region: GeoRegionSpec;
  x: number;
  y: number;
  total: number;
  healthy: number;
  unhealthy: number;
  untested: number;
  avgDelay: number | null;
  minDelay: number | null;
  tier: LatencyTier;
}

interface NodeHealthViewProps {
  proxies: ProxiesOverview;
  subscriptions: Subscription[];
  running: boolean;
  searchQuery: string;
  testingNodes: Set<string>;
  healthTestProgress: { done: number; total: number } | null;
  onTestAllHealth: (targetNames?: string[]) => void;
  onTestSingle: (name: string) => void;
  onProbeNode?: (nodeName: string) => void;
  onGoSubscriptions: () => void;
  embedded?: boolean;
}

// Precompute Natural Earth graticule paths (every 30 deg lat & 60 deg lon)
const GRATICULE_PATHS = (() => {
  const paths: Array<{ d: string; isEquator: boolean }> = [];
  for (const lat of [-30, 0, 30, 60]) {
    let d = "";
    for (let lon = -180; lon <= 180; lon += 10) {
      const [x, y] = projectLonLat(lon, lat);
      d += lon === -180 ? `M${x},${y}` : `L${x},${y}`;
    }
    paths.push({ d, isEquator: lat === 0 });
  }
  for (const lon of [-120, -60, 0, 60, 120]) {
    let d = "";
    for (let lat = -58; lat <= 82; lat += 7) {
      const [x, y] = projectLonLat(lon, lat);
      d += lat === -58 ? `M${x},${y}` : `L${x},${y}`;
    }
    paths.push({ d, isEquator: false });
  }
  return paths;
})();

export function NodeHealthView({
  proxies,
  subscriptions,
  running,
  searchQuery,
  testingNodes,
  healthTestProgress,
  onTestAllHealth,
  onTestSingle,
  onProbeNode,
  onGoSubscriptions,
  embedded = false,
}: NodeHealthViewProps) {
  const [subFilter, setSubFilter] = useState<string>("__all__");
  const [statusFilter, setStatusFilter] = useState<StatusFilter>("all");
  const [selectedRegionCode, setSelectedRegionCode] = useState<string | null>(null);
  const [sortMode, setSortMode] = useState<SortMode>("delay");
  const [mapZoom, setMapZoom] = useState<MapRegionZoom>("world");
  const [hoveredCluster, setHoveredCluster] = useState<RegionCluster | null>(null);
  const [hoveredCountryName, setHoveredCountryName] = useState<string | null>(null);

  // Deduplicate all physical proxy nodes across every proxy group
  const allNodes = useMemo<EnrichedHealthNode[]>(() => {
    const map = new Map<string, ProxyNodeItem>();
    for (const g of proxies.groups) {
      for (const n of g.nodes) {
        if (!isPhysicalNode(n)) continue;
        const existing = map.get(n.name);
        if (!existing) {
          map.set(n.name, n);
        } else if ((!existing.delay && n.delay) || (!existing.subscriptionId && n.subscriptionId)) {
          map.set(n.name, {
            ...existing,
            delay: n.delay ?? existing.delay,
            alive: n.delay ? true : existing.alive && n.alive,
            subscriptionId: existing.subscriptionId || n.subscriptionId,
            subscriptionName: existing.subscriptionName || n.subscriptionName,
          });
        }
      }
    }
    return Array.from(map.values()).map((node) => {
      const parsed = splitNodePrefix(node.name);
      const subKey = getNodeSourceKey(node);
      const subLabel = getNodeSourceLabel(node);
      const status = getNodeHealthStatus(node);
      return {
        node,
        label: parsed.label,
        subKey,
        subLabel,
        region: detectNodeGeoRegion(node.name),
        status,
        delay: node.delay && node.delay > 0 ? node.delay : null,
      };
    });
  }, [proxies.groups]);

  // Subscription filter dropdown options
  const { subOptions, activeSubFilter } = useMemo(() => {
    const counts = new Map<string, { label: string; count: number }>();
    for (const item of allNodes) {
      if (item.subKey && item.subLabel) {
        const cur = counts.get(item.subKey);
        if (cur) cur.count += 1;
        else counts.set(item.subKey, { label: item.subLabel, count: 1 });
      }
    }
    const opts: SelectOption[] = [
      { value: "__all__", label: `全部订阅源 (${allNodes.length})` },
      ...Array.from(counts.entries()).map(([k, v]) => ({
        value: k,
        label: `${v.label} (${v.count})`,
      })),
    ];
    const active = opts.some((o) => o.value === subFilter) ? subFilter : "__all__";
    return { subOptions: opts, activeSubFilter: active };
  }, [allNodes, subFilter]);

  // Base filtered nodes (subscription + search + status, BEFORE region click filter so map shows context)
  const mapVisibleNodes = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return allNodes.filter((item) => {
      if (activeSubFilter !== "__all__" && item.subKey !== activeSubFilter) return false;
      if (statusFilter !== "all" && item.status !== statusFilter) return false;
      if (q) {
        const hay = [
          item.node.name,
          item.node.nodeType,
          item.subLabel || "",
          item.region?.nameZh || "",
          item.region?.nameEn || "",
          item.region?.code || "",
        ]
          .join(" ")
          .toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }, [allNodes, activeSubFilter, statusFilter, searchQuery]);

  // Summary KPI & sub-tab stats across subscription + search filtered scope (always matches rendered list)
  const summary = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    const scope = allNodes.filter((item) => {
      if (activeSubFilter !== "__all__" && item.subKey !== activeSubFilter) return false;
      if (q) {
        const hay = [
          item.node.name,
          item.node.nodeType,
          item.subLabel || "",
          item.region?.nameZh || "",
          item.region?.nameEn || "",
          item.region?.code || "",
        ]
          .join(" ")
          .toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
    let healthy = 0;
    let unhealthy = 0;
    let untested = 0;
    let delaySum = 0;
    let minDelay: number | null = null;
    for (const item of scope) {
      if (item.status === "healthy" && item.delay !== null) {
        healthy += 1;
        delaySum += item.delay;
        if (minDelay === null || item.delay < minDelay) minDelay = item.delay;
      } else if (item.status === "unhealthy") {
        unhealthy += 1;
      } else {
        untested += 1;
      }
    }
    return {
      total: scope.length,
      healthy,
      unhealthy,
      untested,
      avgDelay: healthy > 0 ? Math.round(delaySum / healthy) : null,
      minDelay,
    };
  }, [allNodes, activeSubFilter, searchQuery]);

  // Aggregate nodes into geographic country/region radar clusters
  const { clusters, clusterByWorldId, clusterByCode } = useMemo(() => {
    const grouped = new Map<
      string,
      {
        region: GeoRegionSpec;
        total: number;
        healthy: number;
        unhealthy: number;
        untested: number;
        delays: number[];
      }
    >();

    for (const item of mapVisibleNodes) {
      if (!item.region) continue;
      let entry = grouped.get(item.region.code);
      if (!entry) {
        entry = {
          region: item.region,
          total: 0,
          healthy: 0,
          unhealthy: 0,
          untested: 0,
          delays: [],
        };
        grouped.set(item.region.code, entry);
      }
      entry.total += 1;
      if (item.status === "healthy" && item.delay !== null) {
        entry.healthy += 1;
        entry.delays.push(item.delay);
      } else if (item.status === "unhealthy") {
        entry.unhealthy += 1;
      } else {
        entry.untested += 1;
      }
    }

    const list: RegionCluster[] = Array.from(grouped.values())
      .map((g) => {
        const [x, y] = projectLonLat(g.region.lon, g.region.lat);
        const avgDelay =
          g.delays.length > 0
            ? Math.round(g.delays.reduce((a, b) => a + b, 0) / g.delays.length)
            : null;
        const minDelay = g.delays.length > 0 ? Math.min(...g.delays) : null;
        return {
          region: g.region,
          x,
          y,
          total: g.total,
          healthy: g.healthy,
          unhealthy: g.unhealthy,
          untested: g.untested,
          avgDelay,
          minDelay,
          tier: clusterLatencyTier(avgDelay, g.healthy, g.unhealthy),
        };
      })
      .sort((a, b) => b.total - a.total);

    const byWorldId = new Map<string, RegionCluster>();
    const byCode = new Map<string, RegionCluster>();
    for (const c of list) {
      byCode.set(c.region.code, c);
      if (c.region.worldId) {
        byWorldId.set(c.region.worldId, c);
      }
    }
    return { clusters: list, clusterByWorldId: byWorldId, clusterByCode: byCode };
  }, [mapVisibleNodes]);

  const activeRegionCode =
    selectedRegionCode && clusterByCode.has(selectedRegionCode)
      ? selectedRegionCode
      : null;
  const activeRegionCluster = activeRegionCode
    ? clusterByCode.get(activeRegionCode) || null
    : null;

  // Final filtered & sorted node list below the map
  const displayedNodes = useMemo(() => {
    const filtered = activeRegionCode
      ? mapVisibleNodes.filter((item) => item.region?.code === activeRegionCode)
      : mapVisibleNodes;

    const statusRank = (s: HealthStatus) =>
      s === "healthy" ? 0 : s === "untested" ? 1 : 2;

    return [...filtered].sort((a, b) => {
      if (sortMode === "delay") {
        const da = a.delay ?? (a.status === "untested" ? 99998 : 99999);
        const db = b.delay ?? (b.status === "untested" ? 99998 : 99999);
        if (da !== db) return da - db;
        return a.label.localeCompare(b.label, "zh-CN");
      }
      if (sortMode === "status") {
        const sr = statusRank(a.status) - statusRank(b.status);
        if (sr !== 0) return sr;
        return (a.delay ?? 99999) - (b.delay ?? 99999);
      }
      if (sortMode === "region") {
        const ra = a.region?.nameZh || "zzz";
        const rb = b.region?.nameZh || "zzz";
        const c = ra.localeCompare(rb, "zh-CN");
        if (c !== 0) return c;
        return (a.delay ?? 99999) - (b.delay ?? 99999);
      }
      return a.label.localeCompare(b.label, "zh-CN");
    });
  }, [mapVisibleNodes, activeRegionCode, sortMode]);

  const toggleRegion = (code: string) => {
    setSelectedRegionCode((prev) => (prev === code ? null : code));
  };

  const activeZoomPreset =
    MAP_ZOOM_PRESETS.find((p) => p.id === mapZoom) || MAP_ZOOM_PRESETS[0];
  const mapViewport = useMemo(
    () => computeMapViewport(activeZoomPreset),
    [activeZoomPreset]
  );
  const invPinScale = 1 / Math.sqrt(mapViewport.scale);
  const focusedClusterCode = hoveredCluster?.region.code ?? activeRegionCode;

  const hoveredTooltipPos = useMemo(() => {
    if (!hoveredCluster) return null;
    const sx = (hoveredCluster.x / worldData.width) * mapViewport.scale * 100 + mapViewport.tx;
    const sy = (hoveredCluster.y / worldData.height) * mapViewport.scale * 100 + mapViewport.ty;
    return {
      left: Math.min(86, Math.max(14, sx)),
      top: Math.min(88, Math.max(12, sy)),
      below: sy < 30,
    };
  }, [hoveredCluster, mapViewport]);

  const isTestingAll = Boolean(healthTestProgress);
  const hasNarrowFilter =
    Boolean(activeRegionCluster) ||
    activeSubFilter !== "__all__" ||
    statusFilter !== "all" ||
    searchQuery.trim().length > 0;
  const testFilteredSubset =
    hasNarrowFilter &&
    displayedNodes.length > 0 &&
    displayedNodes.length < allNodes.length;
  const testButtonLabel = testFilteredSubset
    ? activeRegionCluster &&
      activeSubFilter === "__all__" &&
      statusFilter === "all" &&
      !searchQuery.trim()
      ? `检测 ${activeRegionCluster.region.nameZh} (${displayedNodes.length})`
      : `检测当前筛选 (${displayedNodes.length})`
    : "重新检测全部";

  const content = (
    <>
      {/* Section 1: Header & Full Health Check Trigger */}
      <section aria-label="节点健康概览" className="card health-header-bar">
        <div className="health-header-left">
          <div style={{ display: "flex", alignItems: "center", gap: 10, flexWrap: "wrap" }}>
            <h2 className={embedded ? "section-title" : "health-page-title"}>
              全球节点健康度
            </h2>
            {summary.total > 0 && (
              <div className="health-kpi-pills">
                <span className="badge badge-neutral mono">总计 {summary.total}</span>
                <span className="badge badge-success mono">可用 {summary.healthy}</span>
                {summary.unhealthy > 0 && (
                  <span className="badge badge-error mono">不可用 {summary.unhealthy}</span>
                )}
                {summary.untested > 0 && (
                  <span className="badge badge-neutral mono">待检测 {summary.untested}</span>
                )}
                {summary.avgDelay !== null && (
                  <span className="badge badge-primary mono">
                    平均 {summary.avgDelay} ms
                  </span>
                )}
              </div>
            )}
          </div>
          <p className="section-sub">
            通过 Mihomo 内核对所有已加载物理节点执行真实 URL 连通性检测，并在世界地图按国家/地区轮廓可视化分布。
          </p>
        </div>

        <button
          type="button"
          className="btn btn-primary"
          disabled={!running || allNodes.length === 0 || isTestingAll}
          onClick={() =>
            onTestAllHealth(
              testFilteredSubset
                ? displayedNodes.map((item) => item.node.name)
                : undefined
            )
          }
          title={
            !running
              ? "内核尚未就绪"
              : allNodes.length === 0
                ? "请先导入并启用订阅"
                : testFilteredSubset
                  ? `检测当前筛选的 ${displayedNodes.length} 个物理节点`
                  : "检测全部已加载的物理节点"
          }
        >
          {isTestingAll ? (
            <>
              <Loader2 size={15} className="is-spinning" />
              <span className="mono">
                检测中 {healthTestProgress!.done}/{healthTestProgress!.total}
              </span>
            </>
          ) : (
            <>
              <Activity size={15} />
              <span>{testButtonLabel}</span>
            </>
          )}
        </button>
      </section>

      {subscriptions.length === 0 || allNodes.length === 0 ? (
        <section className="card empty-state-box">
          <span className="empty-state-icon">
            <Globe2 size={22} />
          </span>
          <div style={{ fontWeight: 600, fontSize: 15, color: "var(--text)" }}>
            暂无可检测的代理节点
          </div>
          <div style={{ fontSize: 13 }}>
            导入并启用远程订阅或本地 YAML 配置文件后，此处将在世界地图上实时展示全部节点的国家分布与健康延迟。
          </div>
          <button
            type="button"
            className="btn btn-primary"
            style={{ marginTop: 4 }}
            onClick={onGoSubscriptions}
          >
            <Rss size={15} />
            <span>前往订阅页导入</span>
          </button>
        </section>
      ) : (
        <>
          {/* Section 2: Filter Toolbar */}
          <section aria-label="健康度筛选栏" className="card health-filter-bar">
            <div className="health-filter-left">
              <div style={{ minWidth: 185, maxWidth: 240 }}>
                <SelectMenu
                  compact
                  ariaLabel="订阅源筛选"
                  value={activeSubFilter}
                  options={subOptions}
                  onChange={(v) => {
                    setSubFilter(v);
                    setSelectedRegionCode(null);
                  }}
                />
              </div>

              <SlidingTabs
                activeKey={statusFilter}
                syncKey={`${summary.total}-${summary.healthy}-${summary.unhealthy}-${summary.untested}`}
                role="tablist"
                aria-label="健康状态筛选"
                className="seg-tabs"
              >
                {(
                  [
                    ["all", `全部 (${summary.total})`],
                    ["healthy", `可用 (${summary.healthy})`],
                    ["unhealthy", `不可用 (${summary.unhealthy})`],
                    ["untested", `待检测 (${summary.untested})`],
                  ] as const
                ).map(([val, label]) => (
                  <button
                    key={val}
                    type="button"
                    role="tab"
                    aria-selected={statusFilter === val}
                    className={`seg-btn compact ${statusFilter === val ? "active-white" : ""}`}
                    onClick={() => setStatusFilter(val)}
                  >
                    {label}
                  </button>
                ))}
              </SlidingTabs>
            </div>

            <div className="health-filter-right">
              {activeRegionCluster && (
                <button
                  type="button"
                  className="health-region-active-chip"
                  onClick={() => setSelectedRegionCode(null)}
                  title="点击清除国家/地区筛选"
                >
                  <span>
                    {activeRegionCluster.region.flag} {activeRegionCluster.region.nameZh} (
                    {activeRegionCluster.total})
                  </span>
                  <X size={12} />
                </button>
              )}
              <div style={{ width: 132 }}>
                <SelectMenu
                  compact
                  ariaLabel="节点排序方式"
                  value={sortMode}
                  onChange={(v) => setSortMode(v as SortMode)}
                  options={[
                    { value: "delay", label: "延迟从低到高" },
                    { value: "status", label: "按可用状态" },
                    { value: "region", label: "按国家地区" },
                    { value: "name", label: "按节点名称" },
                  ]}
                />
              </div>
            </div>
          </section>

          {/* Section 3: Studio-Grade Country-Level World Map Radar */}
          <section aria-label="世界地图雷达" className="card health-map-card">
            <div className="health-map-head">
              <div>
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <h2 className="section-title">全球节点拓扑雷达</h2>
                  <span className="badge badge-primary mono">
                    {clusters.length} 地区
                  </span>
                </div>
                <p className="section-sub">
                  按国家轮廓与大圆航线映射全球节点健康度；悬浮查看链路脉冲，点击国家或切换区域视角聚焦筛选。
                </p>
              </div>
            </div>

            <div
              className="world-map-stage"
              onDoubleClick={() => {
                if (mapZoom !== "world") setMapZoom("world");
              }}
            >
              {/* Frosted Glass HUD: Top-Left Live Telemetry */}
              <div className="world-map-hud world-map-hud-tl">
                <span className="world-hud-pill">
                  <span className="world-hud-live-dot" aria-hidden="true" />
                  <span className="mono">
                    {summary.healthy}/{summary.total} 在线
                  </span>
                  {summary.minDelay !== null && (
                    <>
                      <span className="world-hud-sep" aria-hidden="true" />
                      <span className="mono world-hud-accent">
                        最快 {summary.minDelay}ms
                      </span>
                    </>
                  )}
                </span>
                {hoveredCountryName && !hoveredCluster && (
                  <span className="world-hud-pill muted">{hoveredCountryName}</span>
                )}
              </div>

              {/* Frosted Glass HUD: Top-Right Region Zoom Switcher */}
              <div className="world-map-hud world-map-hud-tr">
                <SlidingTabs
                  activeKey={mapZoom}
                  role="tablist"
                  aria-label="地图区域视角"
                  className="seg-tabs world-map-zoom-tabs"
                >
                  {MAP_ZOOM_PRESETS.map((preset) => (
                    <button
                      key={preset.id}
                      type="button"
                      role="tab"
                      aria-selected={mapZoom === preset.id}
                      className={`seg-btn compact ${mapZoom === preset.id ? "active-white" : ""}`}
                      onClick={() => setMapZoom(preset.id)}
                    >
                      {preset.label}
                    </button>
                  ))}
                </SlidingTabs>
              </div>

              {/* Zoomable GPU Viewport */}
              <div
                className="world-map-viewport"
                style={{
                  transform: `translate(${mapViewport.tx}%, ${mapViewport.ty}%) scale(${mapViewport.scale})`,
                }}
              >
                <svg
                  viewBox={`0 0 ${worldData.width} ${worldData.height}`}
                  className="world-map-svg"
                  role="img"
                  aria-label="全球代理节点国家分布健康雷达图"
                >
                  <defs>
                    <pattern
                      id="mioMapDotGrid"
                      width="14"
                      height="14"
                      patternUnits="userSpaceOnUse"
                    >
                      <circle cx="7" cy="7" r="0.85" fill="var(--map-dot-color)" />
                    </pattern>
                    <radialGradient id="mioRadarGlow" cx="58%" cy="42%" r="54%">
                      <stop offset="0%" stopColor="var(--map-glow-center)" />
                      <stop offset="100%" stopColor="transparent" />
                    </radialGradient>
                    <radialGradient id="mioRadarGlow2" cx="24%" cy="60%" r="44%">
                      <stop offset="0%" stopColor="var(--map-glow-secondary)" />
                      <stop offset="100%" stopColor="transparent" />
                    </radialGradient>
                    <filter id="mioArcGlow" x="-25%" y="-25%" width="150%" height="150%">
                      <feGaussianBlur stdDeviation="2.6" />
                    </filter>
                  </defs>

                  {/* Atmospheric Ocean Canvas & Micro-Dot Cartographic Grid */}
                  <rect
                    x="0"
                    y="0"
                    width={worldData.width}
                    height={worldData.height}
                    fill="url(#mioRadarGlow)"
                  />
                  <rect
                    x="0"
                    y="0"
                    width={worldData.width}
                    height={worldData.height}
                    fill="url(#mioRadarGlow2)"
                  />
                  <rect
                    x="0"
                    y="0"
                    width={worldData.width}
                    height={worldData.height}
                    fill="url(#mioMapDotGrid)"
                  />

                  {/* Curved Natural Earth Graticules */}
                  <g className="world-map-graticule">
                    {GRATICULE_PATHS.map((g, i) => (
                      <path
                        key={i}
                        d={g.d}
                        className={g.isEquator ? "world-map-equator" : undefined}
                        style={{ strokeWidth: (g.isEquator ? 0.85 : 0.6) * invPinScale }}
                      />
                    ))}
                  </g>

                  {/* 176 Real Natural Earth Country Outlines with Matte Relief */}
                  <g className="world-map-countries">
                    {WORLD_COUNTRIES.map((country) => {
                      const cluster = clusterByWorldId.get(country.id);
                      const isSelected = Boolean(
                        cluster && activeRegionCode === cluster.region.code
                      );
                      const isHovered = Boolean(
                        cluster && hoveredCluster?.region.code === cluster.region.code
                      );
                      const color = cluster ? tierColor(cluster.tier) : undefined;
                      const zhLabel =
                        WORLD_COUNTRY_NAME_ZH[country.id] ||
                        getGeoRegionByWorldId(country.id)?.nameZh ||
                        country.name;
                      return (
                        <path
                          key={country.id}
                          d={country.d}
                          className={`world-country-path ${cluster ? "has-nodes" : ""} ${isSelected ? "selected" : ""} ${isHovered ? "hovered" : ""}`}
                          style={
                            cluster
                              ? {
                                  fill: isSelected
                                    ? `${color}54`
                                    : isHovered
                                      ? `${color}42`
                                      : `${color}28`,
                                  stroke: color,
                                  strokeWidth:
                                    (isSelected || isHovered ? 1.35 : 0.8) * invPinScale,
                                }
                              : { strokeWidth: 0.5 * invPinScale }
                          }
                          onMouseEnter={() => {
                            if (cluster) {
                              setHoveredCluster(cluster);
                              setHoveredCountryName(null);
                            } else {
                              setHoveredCountryName(zhLabel);
                            }
                          }}
                          onMouseLeave={() => {
                            setHoveredCountryName(null);
                            if (cluster) {
                              setHoveredCluster((cur) =>
                                cur?.region.code === cluster.region.code ? null : cur
                              );
                            }
                          }}
                          onClick={() => {
                            if (cluster) toggleRegion(cluster.region.code);
                          }}
                        />
                      );
                    })}
                  </g>

                  {/* Great-Circle Curved Telemetry Arcs from Local Origin */}
                  <g className="world-map-arcs" pointerEvents="none">
                    {clusters.map((cluster) => {
                      const dist = Math.hypot(
                        cluster.x - LOCAL_ORIGIN[0],
                        cluster.y - LOCAL_ORIGIN[1]
                      );
                      if (dist < 10) return null;
                      const d = buildTelemetryArc(
                        LOCAL_ORIGIN[0],
                        LOCAL_ORIGIN[1],
                        cluster.x,
                        cluster.y
                      );
                      const color = tierColor(cluster.tier);
                      const isFocused = focusedClusterCode === cluster.region.code;
                      const hasFocus = Boolean(focusedClusterCode);
                      const isBad = cluster.tier === "bad";
                      return (
                        <g key={`arc-${cluster.region.code}`}>
                          {isFocused && (
                            <path
                              d={d}
                              fill="none"
                              stroke={color}
                              strokeOpacity={0.34}
                              strokeWidth={3.8 * invPinScale}
                              strokeLinecap="round"
                              filter="url(#mioArcGlow)"
                            />
                          )}
                          <path
                            d={d}
                            fill="none"
                            stroke={color}
                            strokeOpacity={
                              isFocused
                                ? 0.92
                                : hasFocus
                                  ? 0.11
                                  : isBad
                                    ? 0.16
                                    : 0.28
                            }
                            strokeWidth={(isFocused ? 1.45 : 0.82) * invPinScale}
                            strokeLinecap="round"
                            strokeDasharray={
                              isBad && !isFocused
                                ? `${2.8 * invPinScale} ${3.8 * invPinScale}`
                                : undefined
                            }
                            className="world-arc-path"
                          />
                          {isFocused && !isBad && (
                            <path
                              d={d}
                              fill="none"
                              stroke="#ffffff"
                              strokeOpacity={0.82}
                              strokeWidth={1.15 * invPinScale}
                              strokeLinecap="round"
                              strokeDasharray={`${5 * invPinScale} ${18 * invPinScale}`}
                              className="world-arc-flow"
                            />
                          )}
                        </g>
                      );
                    })}
                  </g>

                  {/* Local Origin Beacon */}
                  {clusters.length > 0 && (
                    <g
                      transform={`translate(${LOCAL_ORIGIN[0]}, ${LOCAL_ORIGIN[1]})`}
                      className="world-origin-beacon"
                      pointerEvents="none"
                    >
                      <circle
                        r={7 * invPinScale}
                        fill="var(--map-origin-color)"
                        fillOpacity={0.14}
                      />
                      <circle
                        r={3.8 * invPinScale}
                        fill="none"
                        stroke="var(--map-origin-color)"
                        strokeOpacity={0.65}
                        strokeWidth={0.9 * invPinScale}
                      />
                      <circle
                        r={2 * invPinScale}
                        fill="var(--map-origin-color)"
                        stroke="var(--map-pin-stroke)"
                        strokeWidth={0.8 * invPinScale}
                      />
                    </g>
                  )}

                  {/* Sculpted Interactive Region Radar Pins */}
                  <g className="world-map-pins">
                    {clusters.map((cluster) => {
                      const color = tierColor(cluster.tier);
                      const isSelected = activeRegionCode === cluster.region.code;
                      const isHovered =
                        hoveredCluster?.region.code === cluster.region.code;
                      const isEmphasized = isSelected || isHovered;
                      const baseRadius = Math.min(
                        8.8,
                        4.4 + Math.sqrt(cluster.total) * 0.85
                      );
                      const radius = baseRadius * invPinScale;
                      const showPinTag =
                        isSelected || (mapZoom !== "world" && !isHovered);
                      const tagText =
                        cluster.avgDelay !== null
                          ? `${cluster.region.code} ${cluster.avgDelay}ms`
                          : cluster.region.code;
                      const tagWidth = Math.max(30, tagText.length * 4.5 + 10) * invPinScale;
                      const tagHeight = 13.5 * invPinScale;
                      return (
                        <g
                          key={cluster.region.code}
                          transform={`translate(${cluster.x}, ${cluster.y})`}
                          className={`world-pin-group ${isSelected ? "selected" : ""} ${isHovered ? "hovered" : ""}`}
                          onMouseEnter={() => setHoveredCluster(cluster)}
                          onMouseLeave={() =>
                            setHoveredCluster((cur) =>
                              cur?.region.code === cluster.region.code ? null : cur
                            )
                          }
                          onClick={() => toggleRegion(cluster.region.code)}
                          role="button"
                          tabIndex={0}
                          aria-label={`${cluster.region.nameZh} ${cluster.total} 个节点`}
                          onKeyDown={(e) => {
                            if (e.key === "Enter" || e.key === " ") {
                              e.preventDefault();
                              toggleRegion(cluster.region.code);
                            }
                          }}
                        >
                          {/* Outer ambient halo */}
                          <circle
                            r={radius + (isEmphasized ? 7.2 : 4.2) * invPinScale}
                            fill={color}
                            fillOpacity={isEmphasized ? 0.34 : 0.18}
                            className="world-pin-pulse"
                          />
                          {/* Crisp telemetry ring on selection or hover */}
                          {isEmphasized && (
                            <circle
                              r={radius + 3.4 * invPinScale}
                              fill="none"
                              stroke={color}
                              strokeOpacity={0.85}
                              strokeWidth={1.3 * invPinScale}
                            />
                          )}
                          {/* Main sculpted beacon */}
                          <circle
                            r={radius}
                            fill={color}
                            stroke="var(--map-pin-stroke)"
                            strokeWidth={1.35 * invPinScale}
                          />
                          {/* Specular gloss dot on smaller beacons without count */}
                          {cluster.total < 2 && (
                            <circle
                              cx={-radius * 0.28}
                              cy={-radius * 0.28}
                              r={Math.max(0.9, radius * 0.28)}
                              fill="#ffffff"
                              fillOpacity={0.55}
                              pointerEvents="none"
                            />
                          )}
                          {/* Compact count text inside multi-node hubs */}
                          {cluster.total >= 2 && (
                            <text
                              y={0.4 * invPinScale}
                              textAnchor="middle"
                              dominantBaseline="central"
                              className="world-pin-count"
                              style={{ fontSize: `${7 * invPinScale}px` }}
                            >
                              {cluster.total > 99 ? "99+" : cluster.total}
                            </text>
                          )}
                          {/* Minimal crisp callout badge when zoomed or selected */}
                          {showPinTag && (
                            <g
                              transform={`translate(0, ${radius + 4 * invPinScale})`}
                              pointerEvents="none"
                            >
                              <rect
                                x={-tagWidth / 2}
                                y={0}
                                width={tagWidth}
                                height={tagHeight}
                                rx={tagHeight / 2}
                                fill="var(--map-label-bg)"
                                stroke={isSelected ? color : "var(--map-label-stroke)"}
                                strokeWidth={(isSelected ? 1 : 0.7) * invPinScale}
                              />
                              <text
                                y={tagHeight / 2 + 0.3 * invPinScale}
                                textAnchor="middle"
                                dominantBaseline="central"
                                className="world-pin-tag-text"
                                style={{ fontSize: `${6.8 * invPinScale}px` }}
                              >
                                {tagText}
                              </text>
                            </g>
                          )}
                        </g>
                      );
                    })}
                  </g>
                </svg>
              </div>

              {/* Frosted Glass HUD: Bottom-Left Compact Latency Legend */}
              <div className="world-map-hud world-map-hud-bl">
                <div className="world-hud-pill world-hud-legend">
                  <span className="health-legend-item">
                    <span className="legend-dot" style={{ background: "#10b981" }} />
                    <span>≤120ms</span>
                  </span>
                  <span className="health-legend-item">
                    <span className="legend-dot" style={{ background: "#3b82f6" }} />
                    <span>≤300ms</span>
                  </span>
                  <span className="health-legend-item">
                    <span className="legend-dot" style={{ background: "#f59e0b" }} />
                    <span>≤600ms</span>
                  </span>
                  <span className="health-legend-item">
                    <span className="legend-dot" style={{ background: "#ef4444" }} />
                    <span>超时</span>
                  </span>
                  <span className="health-legend-item">
                    <span className="legend-dot" style={{ background: "#94a3b8" }} />
                    <span>待测</span>
                  </span>
                </div>
              </div>

              {/* Frosted Glass HUD: Bottom-Right Active Filter / Reset */}
              {(activeRegionCluster || mapZoom !== "world") && (
                <div className="world-map-hud world-map-hud-br">
                  {activeRegionCluster && (
                    <button
                      type="button"
                      className="world-hud-action"
                      onClick={() => setSelectedRegionCode(null)}
                      title="清除地区筛选"
                    >
                      <span>
                        {activeRegionCluster.region.flag}{" "}
                        {activeRegionCluster.region.nameZh}
                      </span>
                      <span className="mono" style={{ opacity: 0.75 }}>
                        {activeRegionCluster.healthy}/{activeRegionCluster.total}
                      </span>
                      <X size={12} />
                    </button>
                  )}
                  {mapZoom !== "world" && (
                    <button
                      type="button"
                      className="world-hud-action"
                      onClick={() => setMapZoom("world")}
                      title="重置为全球视角（也可双击地图）"
                    >
                      <span>全球视角</span>
                    </button>
                  )}
                </div>
              )}

              {/* Frosted Glass Floating Pin Tooltip (tracks zoomed viewport accurately) */}
              {hoveredCluster && hoveredTooltipPos && (
                <div
                  className={`world-map-tooltip ${hoveredTooltipPos.below ? "below" : ""}`}
                  style={{
                    left: `${hoveredTooltipPos.left}%`,
                    top: `${hoveredTooltipPos.top}%`,
                  }}
                >
                  <div className="world-map-tooltip-title">
                    <span>
                      {hoveredCluster.region.flag} {hoveredCluster.region.nameZh}
                    </span>
                    <span
                      className="world-tooltip-latency mono"
                      style={{ color: tierColor(hoveredCluster.tier) }}
                    >
                      {hoveredCluster.avgDelay !== null
                        ? `${hoveredCluster.avgDelay} ms`
                        : hoveredCluster.unhealthy > 0
                          ? "不可用"
                          : "待检测"}
                    </span>
                  </div>
                  <div className="world-tooltip-bar" aria-hidden="true">
                    <div
                      className="world-tooltip-bar-fill"
                      style={{
                        width: `${hoveredCluster.total > 0 ? Math.round((hoveredCluster.healthy / hoveredCluster.total) * 100) : 0}%`,
                        background: tierColor(hoveredCluster.tier),
                      }}
                    />
                  </div>
                  <div className="world-map-tooltip-meta mono">
                    <span>
                      可用 {hoveredCluster.healthy}/{hoveredCluster.total}
                    </span>
                    {hoveredCluster.minDelay !== null && (
                      <span>最快 {hoveredCluster.minDelay} ms</span>
                    )}
                  </div>
                  <div className="world-map-tooltip-hint">
                    {activeRegionCode === hoveredCluster.region.code
                      ? "点击取消地区筛选"
                      : "点击筛选该地区节点"}
                  </div>
                </div>
              )}
            </div>

            {/* Bottom Quick Region Filter Strip */}
            {clusters.length > 0 && (
              <div className="health-map-foot">
                <div className="health-region-pills">
                  {clusters.slice(0, 12).map((c) => {
                    const active = activeRegionCode === c.region.code;
                    return (
                      <button
                        key={c.region.code}
                        type="button"
                        className={`health-region-pill ${active ? "active" : ""}`}
                        onClick={() => toggleRegion(c.region.code)}
                      >
                        <span
                          className="legend-dot"
                          style={{ background: tierColor(c.tier), width: 6, height: 6 }}
                        />
                        <span>{c.region.nameZh}</span>
                        <span className="mono" style={{ opacity: 0.72 }}>
                          {c.avgDelay !== null ? `${c.avgDelay}ms` : c.total}
                        </span>
                      </button>
                    );
                  })}
                </div>
              </div>
            )}
          </section>

          {/* Section 4: Filtered Node Health List */}
          <section aria-label="节点健康明细列表" className="card health-list-card">
            <div className="health-list-head">
              <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <h2 className="section-title">
                  {activeRegionCluster
                    ? `${activeRegionCluster.region.flag} ${activeRegionCluster.region.nameZh} 节点明细`
                    : "全部物理节点健康明细"}
                </h2>
                <span className="badge badge-neutral mono">
                  {displayedNodes.length} 个节点
                </span>
              </div>
              <span style={{ fontSize: 12, color: "var(--text-sub)" }}>
                点击单节点右侧按钮可独立重测延迟
              </span>
            </div>

            {displayedNodes.length === 0 ? (
              <div className="empty-state-box" style={{ padding: "28px 16px" }}>
                <div style={{ fontSize: 13 }}>当前筛选条件下没有匹配的节点</div>
              </div>
            ) : (
              <div className="health-node-grid">
                {displayedNodes.map((item) => {
                  const isTesting = testingNodes.has(item.node.name);
                  return (
                    <div
                      key={item.node.name}
                      className={`health-node-row ${item.status}`}
                    >
                      <div className="health-node-main">
                        <span
                          className="health-node-status-icon"
                          title={
                            isTesting
                              ? "检测中"
                              : item.status === "healthy"
                                ? "可用"
                                : item.status === "unhealthy"
                                  ? "超时/不可用"
                                  : "尚未测速"
                          }
                        >
                          {isTesting ? (
                            <Loader2
                              size={15}
                              className="is-spinning"
                              style={{ color: "var(--primary)" }}
                            />
                          ) : item.status === "healthy" ? (
                            <CheckCircle2 size={15} style={{ color: "#10b981" }} />
                          ) : item.status === "unhealthy" ? (
                            <XCircle size={15} style={{ color: "var(--error)" }} />
                          ) : (
                            <Clock size={15} style={{ color: "var(--text-muted)" }} />
                          )}
                        </span>

                        <div style={{ minWidth: 0, flex: 1 }}>
                          <div className="health-node-name" title={item.node.name}>
                            {item.label}
                          </div>
                          <div className="health-node-meta">
                            <span>{item.node.nodeType}</span>
                            {item.region && (
                              <>
                                <span>·</span>
                                <span>
                                  {item.region.flag} {item.region.nameZh}
                                </span>
                              </>
                            )}
                            {item.subLabel && (
                              <>
                                <span>·</span>
                                <span title={item.subLabel}>{item.subLabel}</span>
                              </>
                            )}
                          </div>
                        </div>
                      </div>

                      <div className="health-node-right">
                        <span
                          className={`${delayBadgeClass(item.delay, item.status !== "unhealthy")} mono`}
                        >
                          {isTesting
                            ? "检测中"
                            : item.delay !== null
                              ? `${item.delay} ms`
                              : item.status === "unhealthy"
                                ? "超时"
                                : "待测"}
                        </span>
                        {onProbeNode && (
                          <button
                            type="button"
                            className="btn btn-secondary btn-sm btn-icon"
                            disabled={!running}
                            title={`检测 ${item.label} 出口 IP 与 AI/流媒体解锁`}
                            aria-label={`检测 ${item.label} 出口与解锁`}
                            onClick={() => onProbeNode(item.node.name)}
                          >
                            <ShieldCheck size={13} />
                          </button>
                        )}
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm btn-icon"
                          disabled={!running || isTesting}
                          title={`单独检测 ${item.label}`}
                          aria-label={`检测 ${item.label}`}
                          onClick={() => onTestSingle(item.node.name)}
                        >
                          <RefreshCw
                            size={13}
                            className={isTesting ? "is-spinning" : ""}
                          />
                        </button>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </section>
        </>
      )}
    </>
  );

  return embedded ? content : <div className="workspace-inner">{content}</div>;
}
