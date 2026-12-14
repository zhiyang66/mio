import { useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  Compass,
  Pause,
  Play,
  RotateCcw,
  ShieldCheck,
  Sparkles,
  Zap,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import worldData from "../data/worldCountries.json";
import { formatBytes, formatRate } from "../lib/format";
import {
  detectNodeGeoRegion,
  projectLonLat,
  WORLD_MAP_HEIGHT,
  WORLD_MAP_WIDTH,
  type GeoRegionSpec,
} from "../lib/geoNodes";
import {
  clusterLatencyTier,
  delayBadgeClass,
  isPhysicalNode,
  splitNodePrefix,
  tierColor,
} from "../lib/proxyNodes";
import { SelectMenu, type SelectOption } from "./SelectMenu";
import type {
  ConnectionsSnapshot,
  ProxiesOverview,
  ProxyGroupItem,
  ProxyNodeItem,
  RuntimeMode,
  TrafficSnapshot,
} from "../types";

export interface GlobeViewProps {
  proxies: ProxiesOverview;
  running: boolean;
  windowVisible?: boolean;
  runtimeMode?: RuntimeMode;
  connections?: ConnectionsSnapshot;
  traffic?: TrafficSnapshot;
  searchQuery: string;
  testingNodes: Set<string>;
  onSelectProxy: (group: string, name: string) => void;
  onTestSingle: (name: string) => void;
  onProbeNode?: (nodeName: string) => void;
}

type GlobeMode = "flow" | "distribution";

interface RegionCluster {
  region: GeoRegionSpec;
  nodes: ProxyNodeItem[];
  bestNode: ProxyNodeItem | null;
  bestDelay: number | null;
  aliveCount: number;
  unhealthyCount: number;
  activeConnections: number;
  activeBytes: number;
  hasSelectedNode: boolean;
  unitX: number;
  unitY: number;
  unitZ: number;
}

interface GlobePalette {
  glowCenter: string;
  graticule: string;
  origin: string;
  primary: string;
  download: string;
  labelBg: string;
  labelFg: string;
  isDark: boolean;
}

interface ProjectedBeacon {
  code: string;
  sx: number;
  sy: number;
  z: number;
  radius: number;
}

const DEG2RAD = Math.PI / 180;
const ORIGIN_LON = 106.5;
const ORIGIN_LAT = 33.0;
const DEFAULT_ROT_LON = 108;
const DEFAULT_ROT_LAT = 20;
const MIN_ZOOM = 0.78;
const MAX_ZOOM = 1.85;
const ALL_NODES_KEY = "__all__";

function lonLatToUnit(lonDeg: number, latDeg: number): [number, number, number] {
  const phi = latDeg * DEG2RAD;
  const lam = lonDeg * DEG2RAD;
  const cosPhi = Math.cos(phi);
  return [cosPhi * Math.sin(lam), -Math.sin(phi), cosPhi * Math.cos(lam)];
}

const ORIGIN_UNIT = lonLatToUnit(ORIGIN_LON, ORIGIN_LAT);

// Cached unit-sphere coordinates [x0, y0, z0, ...] sampled once from worldCountries.json
let cachedLandPoints: Float32Array | null = null;

function getLandPoints(): Float32Array {
  if (cachedLandPoints) return cachedLandPoints;

  const maskW = 500;
  const maskH = 240;
  const scaleX = maskW / WORLD_MAP_WIDTH;
  const scaleY = maskH / WORLD_MAP_HEIGHT;

  const offscreen = document.createElement("canvas");
  offscreen.width = maskW;
  offscreen.height = maskH;
  const ctx = offscreen.getContext("2d", { willReadFrequently: true });
  if (!ctx) {
    cachedLandPoints = new Float32Array(0);
    return cachedLandPoints;
  }

  ctx.clearRect(0, 0, maskW, maskH);
  ctx.scale(scaleX, scaleY);
  ctx.fillStyle = "#ffffff";
  const countries = worldData.countries as Array<{ d: string }>;
  for (let i = 0; i < countries.length; i += 1) {
    const path = new Path2D(countries[i].d);
    ctx.fill(path);
  }

  const imgData = ctx.getImageData(0, 0, maskW, maskH).data;
  const samples: number[] = [];
  const totalSamples = 2900;
  const goldenAngle = Math.PI * (3 - Math.sqrt(5));

  for (let i = 0; i < totalSamples; i += 1) {
    const y = 1 - (i / (totalSamples - 1)) * 2;
    const latDeg = Math.asin(y) / DEG2RAD;
    if (latDeg < -57 || latDeg > 82) continue;
    const theta = goldenAngle * i;
    let lonDeg = (((theta / DEG2RAD) % 360) + 540) % 360 - 180;
    if (lonDeg === -180) lonDeg = 180;

    const [px, py] = projectLonLat(lonDeg, latDeg);
    const mx = Math.min(maskW - 1, Math.max(0, Math.round(px * scaleX)));
    const my = Math.min(maskH - 1, Math.max(0, Math.round(py * scaleY)));
    const alpha = imgData[(my * maskW + mx) * 4 + 3];
    if (alpha > 96) {
      const [ux, uy, uz] = lonLatToUnit(lonDeg, latDeg);
      samples.push(ux, uy, uz);
    }
  }

  cachedLandPoints = new Float32Array(samples);
  return cachedLandPoints;
}

function readGlobePalette(): GlobePalette {
  const root = document.documentElement;
  const style = getComputedStyle(root);
  const pick = (name: string, fallback: string) =>
    style.getPropertyValue(name).trim() || fallback;

  const themeMode = root.getAttribute("data-theme-mode");
  const isDark =
    themeMode === "dark" ||
    (themeMode !== "light" && root.classList.contains("dark"));

  return {
    glowCenter: pick(
      "--map-glow-center",
      isDark ? "rgba(96, 165, 250, 0.22)" : "rgba(59, 130, 246, 0.16)",
    ),
    graticule: pick(
      "--map-graticule",
      isDark ? "rgba(148, 163, 184, 0.14)" : "rgba(71, 85, 105, 0.14)",
    ),
    origin: pick("--map-origin-color", "#22d3ee"),
    primary: pick("--primary", "#3b82f6"),
    download: pick("--download", "#38bdf8"),
    labelBg: pick(
      "--map-label-bg",
      isDark ? "rgba(15, 23, 42, 0.84)" : "rgba(255, 255, 255, 0.88)",
    ),
    labelFg: pick("--map-label-fg", isDark ? "#e2e8f0" : "#1e293b"),
    isDark,
  };
}

function parseColorRgb(color: string): [number, number, number] {
  const trimmed = color.trim();
  if (trimmed.startsWith("#")) {
    const hex = trimmed.slice(1);
    if (hex.length === 3) {
      return [
        parseInt(hex[0] + hex[0], 16),
        parseInt(hex[1] + hex[1], 16),
        parseInt(hex[2] + hex[2], 16),
      ];
    }
    if (hex.length >= 6) {
      return [
        parseInt(hex.slice(0, 2), 16),
        parseInt(hex.slice(2, 4), 16),
        parseInt(hex.slice(4, 6), 16),
      ];
    }
  }
  const m = trimmed.match(/rgba?\(\s*(\d+)[\s,]+(\d+)[\s,]+(\d+)/i);
  if (m) {
    return [Number(m[1]), Number(m[2]), Number(m[3])];
  }
  return [59, 130, 246];
}

function rgba(rgb: [number, number, number], alpha: number): string {
  return `rgba(${rgb[0]}, ${rgb[1]}, ${rgb[2]}, ${alpha.toFixed(3)})`;
}

function drawRoundedRect(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  r: number,
) {
  if (typeof ctx.roundRect === "function") {
    ctx.beginPath();
    ctx.roundRect(x, y, w, h, r);
    return;
  }
  const radius = Math.min(r, w / 2, h / 2);
  ctx.beginPath();
  ctx.moveTo(x + radius, y);
  ctx.arcTo(x + w, y, x + w, y + h, radius);
  ctx.arcTo(x + w, y + h, x, y + h, radius);
  ctx.arcTo(x, y + h, x, y, radius);
  ctx.arcTo(x, y, x + w, y, radius);
  ctx.closePath();
}

function slerpUnit(
  a: [number, number, number],
  b: [number, number, number],
  t: number,
): [number, number, number] {
  const dot = Math.max(
    -1,
    Math.min(1, a[0] * b[0] + a[1] * b[1] + a[2] * b[2]),
  );
  const omega = Math.acos(dot);
  if (omega < 0.001) return a;
  const sinOmega = Math.sin(omega);
  const w0 = Math.sin((1 - t) * omega) / sinOmega;
  const w1 = Math.sin(t * omega) / sinOmega;
  return [
    a[0] * w0 + b[0] * w1,
    a[1] * w0 + b[1] * w1,
    a[2] * w0 + b[2] * w1,
  ];
}

function normalizeLon(deg: number): number {
  let v = (((deg + 180) % 360) + 360) % 360 - 180;
  if (v === -180) v = 180;
  return v;
}

function shortestLonDelta(fromDeg: number, toDeg: number): number {
  return normalizeLon(toDeg - fromDeg);
}

function prefersReducedMotion(): boolean {
  if (typeof window === "undefined" || !window.matchMedia) return false;
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

export function GlobeView({
  proxies,
  running,
  windowVisible = true,
  runtimeMode = "desktop",
  connections,
  traffic,
  searchQuery,
  testingNodes,
  onSelectProxy,
  onTestSingle,
  onProbeNode,
}: GlobeViewProps) {
  const [mode, setMode] = useState<GlobeMode>("flow");
  const [selectedGroupName, setSelectedGroupName] = useState<string>("");
  const [selectedRegionCode, setSelectedRegionCode] = useState<string | null>(
    null,
  );
  const [hoveredRegionCode, setHoveredRegionCode] = useState<string | null>(
    null,
  );
  const [autoRotate, setAutoRotate] = useState<boolean>(
    () => !prefersReducedMotion(),
  );
  const [isDragging, setIsDragging] = useState<boolean>(false);

  const canvasBoxRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  // Groups that contain physical nodes
  const candidateGroups = useMemo<ProxyGroupItem[]>(() => {
    const withNodes = proxies.groups.filter((g) =>
      g.nodes.some((n) => isPhysicalNode(n)),
    );
    return withNodes.length > 0 ? withNodes : proxies.groups;
  }, [proxies.groups]);

  const effectiveGroupKey = useMemo<string>(() => {
    if (selectedGroupName === ALL_NODES_KEY) return ALL_NODES_KEY;
    if (
      selectedGroupName &&
      candidateGroups.some((g) => g.name === selectedGroupName)
    ) {
      return selectedGroupName;
    }
    const firstSelector = candidateGroups.find(
      (g) => g.groupType.toLowerCase() === "selector",
    );
    return firstSelector?.name ?? candidateGroups[0]?.name ?? ALL_NODES_KEY;
  }, [candidateGroups, selectedGroupName]);

  const activeGroup = useMemo<ProxyGroupItem | null>(() => {
    if (effectiveGroupKey === ALL_NODES_KEY) return null;
    return candidateGroups.find((g) => g.name === effectiveGroupKey) ?? null;
  }, [candidateGroups, effectiveGroupKey]);

  const canSelectInGroup = Boolean(
    activeGroup && activeGroup.groupType.toLowerCase() === "selector",
  );

  const groupOptions = useMemo<SelectOption[]>(
    () => [
      { value: ALL_NODES_KEY, label: "全部物理节点" },
      ...candidateGroups.map((g) => ({
        value: g.name,
        label:
          g.resolvedNow || g.now
            ? `${g.name} (${g.resolvedNow || g.now})`
            : g.name,
      })),
    ],
    [candidateGroups],
  );

  // Deduplicated all physical nodes across overview
  const allPhysicalNodes = useMemo<ProxyNodeItem[]>(() => {
    const seen = new Map<string, ProxyNodeItem>();
    const raw = proxies.allNodes ?? [];
    for (const n of raw) {
      if (isPhysicalNode(n) && !seen.has(n.name)) seen.set(n.name, n);
    }
    if (seen.size === 0) {
      for (const g of proxies.groups) {
        for (const n of g.nodes) {
          if (isPhysicalNode(n) && !seen.has(n.name)) seen.set(n.name, n);
        }
      }
    }
    return Array.from(seen.values());
  }, [proxies.allNodes, proxies.groups]);

  // Scoped physical nodes for current view
  const physicalNodes = useMemo<ProxyNodeItem[]>(() => {
    if (!activeGroup) return allPhysicalNodes;
    return activeGroup.nodes.filter((n) => isPhysicalNode(n));
  }, [activeGroup, allPhysicalNodes]);

  const scopedNodeNames = useMemo(
    () => new Set(physicalNodes.map((n) => n.name)),
    [physicalNodes],
  );

  // Aggregate active connections strictly aligned with current scope (all vs activeGroup)
  const activeConnStats = useMemo(() => {
    const byRegion = new Map<string, { count: number; bytes: number }>();
    const byNode = new Map<string, { count: number; bytes: number }>();
    let scopedProxyConns = 0;
    let totalProxyConns = 0;

    const list = connections?.connections ?? [];
    for (const c of list) {
      if (!c.chains || c.chains.length === 0) continue;
      // Backend already reversed chains to [topGroup, ..., actualExitNode]
      const exitNode = c.chains[c.chains.length - 1];
      const upper = (exitNode || "").trim().toUpperCase();
      if (
        !upper ||
        upper === "DIRECT" ||
        upper === "REJECT" ||
        upper === "REJECT-DROP" ||
        upper === "PASS" ||
        upper === "COMPATIBLE"
      ) {
        continue;
      }
      totalProxyConns += 1;

      if (activeGroup && !scopedNodeNames.has(exitNode)) {
        continue;
      }

      scopedProxyConns += 1;
      const bytes = (c.upload || 0) + (c.download || 0);
      const prevNode = byNode.get(exitNode);
      if (prevNode) {
        prevNode.count += 1;
        prevNode.bytes += bytes;
      } else {
        byNode.set(exitNode, { count: 1, bytes });
      }

      const geo = detectNodeGeoRegion(exitNode);
      if (geo) {
        const prev = byRegion.get(geo.code);
        if (prev) {
          prev.count += 1;
          prev.bytes += bytes;
        } else {
          byRegion.set(geo.code, { count: 1, bytes });
        }
      }
    }

    return { byRegion, byNode, scopedProxyConns, totalProxyConns };
  }, [connections, activeGroup, scopedNodeNames]);

  // Build region clusters from scoped physical nodes
  const { clusters, activeExitName } = useMemo(() => {
    const currentExit = activeGroup
      ? activeGroup.resolvedNow || activeGroup.now || null
      : proxies.groups.find((g) => g.groupType.toLowerCase() === "selector")
          ?.resolvedNow ||
        proxies.groups[0]?.resolvedNow ||
        proxies.groups[0]?.now ||
        null;

    const map = new Map<string, RegionCluster>();

    for (const node of physicalNodes) {
      const geo = detectNodeGeoRegion(node.name);
      if (!geo) continue;

      let cluster = map.get(geo.code);
      if (!cluster) {
        const [ux, uy, uz] = lonLatToUnit(geo.lon, geo.lat);
        const connStat = activeConnStats.byRegion.get(geo.code);
        cluster = {
          region: geo,
          nodes: [],
          bestNode: null,
          bestDelay: null,
          aliveCount: 0,
          unhealthyCount: 0,
          activeConnections: connStat?.count ?? 0,
          activeBytes: connStat?.bytes ?? 0,
          hasSelectedNode: false,
          unitX: ux,
          unitY: uy,
          unitZ: uz,
        };
        map.set(geo.code, cluster);
      }

      cluster.nodes.push(node);
      if (currentExit && node.name === currentExit) {
        cluster.hasSelectedNode = true;
      }
      if (node.delay && node.delay > 0) {
        cluster.aliveCount += 1;
        if (cluster.bestDelay === null || node.delay < cluster.bestDelay) {
          cluster.bestDelay = node.delay;
          cluster.bestNode = node;
        }
      } else if (node.alive === false) {
        cluster.unhealthyCount += 1;
      }
    }

    const list = Array.from(map.values()).map((c) => {
      if (!c.bestNode && c.nodes.length > 0) {
        c.bestNode = c.nodes[0];
      }
      c.nodes.sort((a, b) => {
        if (currentExit && a.name === currentExit) return -1;
        if (currentExit && b.name === currentExit) return 1;
        const da = a.delay && a.delay > 0 ? a.delay : a.alive === false ? 999999 : 99999;
        const db = b.delay && b.delay > 0 ? b.delay : b.alive === false ? 999999 : 99999;
        if (da !== db) return da - db;
        return a.name.localeCompare(b.name);
      });
      return c;
    });

    list.sort((a, b) => {
      if (b.activeConnections !== a.activeConnections) {
        return b.activeConnections - a.activeConnections;
      }
      if (a.hasSelectedNode !== b.hasSelectedNode) {
        return a.hasSelectedNode ? -1 : 1;
      }
      return b.nodes.length - a.nodes.length;
    });

    return {
      clusters: list,
      activeExitName: currentExit,
    };
  }, [activeGroup, physicalNodes, proxies.groups, activeConnStats]);

  // Clear selected region if it disappeared after group switch
  useEffect(() => {
    if (
      selectedRegionCode &&
      !clusters.some((c) => c.region.code === selectedRegionCode)
    ) {
      setSelectedRegionCode(null);
    }
  }, [clusters, selectedRegionCode]);

  const inspectedCluster = useMemo(() => {
    const code = selectedRegionCode ?? hoveredRegionCode;
    if (!code) return null;
    return clusters.find((c) => c.region.code === code) ?? null;
  }, [clusters, selectedRegionCode, hoveredRegionCode]);

  const inspectedTier = useMemo(() => {
    if (!inspectedCluster) return "untested" as const;
    return clusterLatencyTier(
      inspectedCluster.bestDelay,
      inspectedCluster.aliveCount,
      inspectedCluster.unhealthyCount,
    );
  }, [inspectedCluster]);

  const displayedNodes = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    const base = selectedRegionCode
      ? clusters.find((c) => c.region.code === selectedRegionCode)?.nodes ?? []
      : physicalNodes;
    const filtered = q
      ? base.filter((n) => n.name.toLowerCase().includes(q))
      : base;
    return filtered.slice(0, 24);
  }, [clusters, physicalNodes, selectedRegionCode, searchQuery]);

  // Mutable camera & render refs (zero React re-renders per frame)
  const camRef = useRef({
    rotLon: DEFAULT_ROT_LON,
    rotLat: DEFAULT_ROT_LAT,
    targetLon: null as number | null,
    targetLat: null as number | null,
    velLon: 0,
    velLat: 0,
    zoom: 1,
    targetZoom: 1,
    dragging: false,
    dragMoved: false,
    lastX: 0,
    lastY: 0,
    pinchDist: 0,
  });
  const activePointersRef = useRef<Map<number, { x: number; y: number }>>(
    new Map(),
  );

  const renderDataRef = useRef({
    clusters,
    mode,
    autoRotate,
    selectedRegionCode,
    hoveredRegionCode,
    originLabel: runtimeMode === "openwrt" ? "路由器" : "本机",
    windowVisible,
  });
  renderDataRef.current = {
    clusters,
    mode,
    autoRotate,
    selectedRegionCode,
    hoveredRegionCode,
    originLabel: runtimeMode === "openwrt" ? "路由器" : "本机",
    windowVisible,
  };

  const projectedBeaconsRef = useRef<ProjectedBeacon[]>([]);
  const loopControlRef = useRef<{ start: () => void; stop: () => void } | null>(
    null,
  );

  // Immediately pause/resume RAF when Tauri windowVisible toggles (e.g. hide to tray)
  useEffect(() => {
    if (windowVisible) {
      loopControlRef.current?.start();
    } else {
      loopControlRef.current?.stop();
    }
  }, [windowVisible]);

  // Focus camera smoothly on a region
  const focusRegion = (cluster: RegionCluster) => {
    camRef.current.targetLon = cluster.region.lon;
    camRef.current.targetLat = Math.max(-45, Math.min(55, cluster.region.lat));
    camRef.current.velLon = 0;
    camRef.current.velLat = 0;
  };

  const handleResetView = () => {
    setSelectedRegionCode(null);
    camRef.current.targetLon = DEFAULT_ROT_LON;
    camRef.current.targetLat = DEFAULT_ROT_LAT;
    camRef.current.targetZoom = 1;
    camRef.current.velLon = 0;
    camRef.current.velLat = 0;
  };

  const handleZoomStep = (delta: number) => {
    camRef.current.targetZoom = Math.max(
      MIN_ZOOM,
      Math.min(MAX_ZOOM, camRef.current.targetZoom + delta),
    );
  };

  // Main Canvas 3D render loop — strictly active ONLY while mounted, tab visible, & windowVisible
  useEffect(() => {
    const canvas = canvasRef.current;
    const canvasBox = canvasBoxRef.current;
    if (!canvas || !canvasBox) return;

    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    const landPoints = getLandPoints();
    let palette = readGlobePalette();
    let paletteRgbs = {
      primary: parseColorRgb(palette.primary),
      origin: parseColorRgb(palette.origin),
      download: parseColorRgb(palette.download),
    };

    const refreshPalette = () => {
      palette = readGlobePalette();
      paletteRgbs = {
        primary: parseColorRgb(palette.primary),
        origin: parseColorRgb(palette.origin),
        download: parseColorRgb(palette.download),
      };
    };

    const themeObserver = new MutationObserver(refreshPalette);
    themeObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme", "data-theme-mode", "class", "style"],
    });

    let width = 0;
    let height = 0;
    let dpr = 1;

    // Only update internal pixel buffer; never override CSS width/height to avoid ResizeObserver loops
    const resize = () => {
      const rect = canvasBox.getBoundingClientRect();
      const nextW = Math.max(260, Math.round(rect.width));
      const nextH = Math.max(260, Math.round(rect.height));
      const nextDpr = Math.min(window.devicePixelRatio || 1, 2);
      if (nextW === width && nextH === height && nextDpr === dpr) return;
      width = nextW;
      height = nextH;
      dpr = nextDpr;
      canvas.width = Math.floor(width * dpr);
      canvas.height = Math.floor(height * dpr);
    };

    resize();
    const resizeObserver = new ResizeObserver(resize);
    resizeObserver.observe(canvasBox);

    let rafId = 0;
    let disposed = false;
    let lastTs = performance.now();
    let elapsed = 0;

    // Pre-allocated bucket arrays for batched land-dot rendering (5 draw calls instead of ~900)
    const backDots: number[] = [];
    const frontBuckets: [number[], number[], number[], number[]] = [[], [], [], []];

    const project3D = (
      ux: number,
      uy: number,
      uz: number,
      cosLon: number,
      sinLon: number,
      cosLat: number,
      sinLat: number,
      cx: number,
      cy: number,
      radius: number,
      alt = 1,
    ) => {
      const x1 = ux * cosLon - uz * sinLon;
      const z1 = ux * sinLon + uz * cosLon;
      const y2 = uy * cosLat + z1 * sinLat;
      const z2 = -uy * sinLat + z1 * cosLat;
      const persp = 2.8 / (2.8 - z2 * 0.42);
      return {
        sx: cx + x1 * radius * alt * persp,
        sy: cy + y2 * radius * alt * persp,
        z: z2,
      };
    };

    const drawFrame = (now: number) => {
      if (disposed || document.hidden || !renderDataRef.current.windowVisible) {
        rafId = 0;
        return;
      }

      const dt = Math.min(0.05, Math.max(0.001, (now - lastTs) / 1000));
      lastTs = now;
      elapsed += dt;

      const cam = camRef.current;
      const data = renderDataRef.current;

      // Smoothly ease zoom toward targetZoom
      const zoomDiff = cam.targetZoom - cam.zoom;
      if (Math.abs(zoomDiff) > 0.0008) {
        cam.zoom += zoomDiff * (1 - Math.exp(-12 * dt));
      } else {
        cam.zoom = cam.targetZoom;
      }

      // Update camera rotation / inertia / smooth target focus
      if (!cam.dragging) {
        if (cam.targetLon !== null && cam.targetLat !== null) {
          const dLon = shortestLonDelta(cam.rotLon, cam.targetLon);
          const dLat = cam.targetLat - cam.rotLat;
          const ease = 1 - Math.exp(-7 * dt);
          cam.rotLon = normalizeLon(cam.rotLon + dLon * ease);
          cam.rotLat += dLat * ease;
          if (Math.abs(dLon) < 0.15 && Math.abs(dLat) < 0.15) {
            cam.rotLon = cam.targetLon;
            cam.rotLat = cam.targetLat;
            cam.targetLon = null;
            cam.targetLat = null;
          }
        } else {
          if (Math.abs(cam.velLon) > 0.01 || Math.abs(cam.velLat) > 0.01) {
            cam.rotLon = normalizeLon(cam.rotLon + cam.velLon * dt * 60);
            cam.rotLat = Math.max(
              -62,
              Math.min(62, cam.rotLat + cam.velLat * dt * 60),
            );
            const damp = Math.pow(0.91, dt * 60);
            cam.velLon *= damp;
            cam.velLat *= damp;
          } else if (
            data.autoRotate &&
            !data.hoveredRegionCode &&
            !data.selectedRegionCode
          ) {
            cam.rotLon = normalizeLon(cam.rotLon + 6.5 * dt);
          }
        }
      }

      ctx.save();
      ctx.scale(dpr, dpr);
      ctx.clearRect(0, 0, width, height);

      const isWide = width > 720;
      const cx = isWide ? width * 0.44 : width * 0.5;
      const cy = height * 0.52;
      const baseRadius = Math.min(width * 0.34, height * 0.41);
      const radius = baseRadius * cam.zoom;

      const lonRad = cam.rotLon * DEG2RAD;
      const latRad = cam.rotLat * DEG2RAD;
      const cosLon = Math.cos(lonRad);
      const sinLon = Math.sin(lonRad);
      const cosLat = Math.cos(latRad);
      const sinLat = Math.sin(latRad);

      // 1. Ambient radial halo behind sphere
      const haloGrad = ctx.createRadialGradient(
        cx,
        cy,
        radius * 0.65,
        cx,
        cy,
        radius * 1.48,
      );
      haloGrad.addColorStop(0, palette.glowCenter);
      haloGrad.addColorStop(1, "rgba(0,0,0,0)");
      ctx.fillStyle = haloGrad;
      ctx.beginPath();
      ctx.arc(cx, cy, radius * 1.48, 0, Math.PI * 2);
      ctx.fill();

      // 2. Sphere core body + subtle Fresnel rim
      const sphereGrad = ctx.createRadialGradient(
        cx - radius * 0.28,
        cy - radius * 0.28,
        radius * 0.12,
        cx,
        cy,
        radius * 1.04,
      );
      if (palette.isDark) {
        sphereGrad.addColorStop(0, rgba(paletteRgbs.primary, 0.14));
        sphereGrad.addColorStop(0.75, "rgba(9, 14, 28, 0.72)");
        sphereGrad.addColorStop(1, rgba(paletteRgbs.primary, 0.26));
      } else {
        sphereGrad.addColorStop(0, "rgba(255, 255, 255, 0.78)");
        sphereGrad.addColorStop(0.78, rgba(paletteRgbs.primary, 0.08));
        sphereGrad.addColorStop(1, rgba(paletteRgbs.primary, 0.22));
      }
      ctx.fillStyle = sphereGrad;
      ctx.beginPath();
      ctx.arc(cx, cy, radius, 0, Math.PI * 2);
      ctx.fill();

      ctx.strokeStyle = rgba(paletteRgbs.primary, palette.isDark ? 0.34 : 0.26);
      ctx.lineWidth = 1.25;
      ctx.beginPath();
      ctx.arc(cx, cy, radius, 0, Math.PI * 2);
      ctx.stroke();

      // 3. Subtle latitude graticule lines
      ctx.strokeStyle = palette.graticule;
      ctx.lineWidth = 0.75;
      const latLines = [-45, 0, 45];
      for (const latDeg of latLines) {
        ctx.beginPath();
        let started = false;
        for (let lonDeg = -180; lonDeg <= 180; lonDeg += 10) {
          const [ux, uy, uz] = lonLatToUnit(lonDeg, latDeg);
          const p = project3D(
            ux,
            uy,
            uz,
            cosLon,
            sinLon,
            cosLat,
            sinLat,
            cx,
            cy,
            radius,
          );
          if (p.z > 0) {
            if (!started) {
              ctx.moveTo(p.sx, p.sy);
              started = true;
            } else {
              ctx.lineTo(p.sx, p.sy);
            }
          } else {
            started = false;
          }
        }
        ctx.stroke();
      }

      // 4. World land dot matrix — batched into 5 depth buckets for low CPU overhead
      backDots.length = 0;
      frontBuckets[0].length = 0;
      frontBuckets[1].length = 0;
      frontBuckets[2].length = 0;
      frontBuckets[3].length = 0;

      const dotCount = landPoints.length / 3;
      const frontColor = paletteRgbs.primary;
      for (let i = 0; i < dotCount; i += 1) {
        const ux = landPoints[i * 3];
        const uy = landPoints[i * 3 + 1];
        const uz = landPoints[i * 3 + 2];

        const x1 = ux * cosLon - uz * sinLon;
        const z1 = ux * sinLon + uz * cosLon;
        const y2 = uy * cosLat + z1 * sinLat;
        const z2 = -uy * sinLat + z1 * cosLat;

        const persp = 2.8 / (2.8 - z2 * 0.42);
        const sx = cx + x1 * radius * persp;
        const sy = cy + y2 * radius * persp;

        if (z2 < 0) {
          backDots.push(sx, sy);
        } else {
          const bucketIdx = Math.min(3, Math.floor(z2 * 4));
          frontBuckets[bucketIdx].push(sx, sy);
        }
      }

      // Draw back hemisphere dots in 1 batch
      if (backDots.length > 0) {
        ctx.fillStyle = rgba(frontColor, palette.isDark ? 0.1 : 0.08);
        ctx.beginPath();
        for (let i = 0; i < backDots.length; i += 2) {
          ctx.rect(backDots[i] - 0.8, backDots[i + 1] - 0.8, 1.6, 1.6);
        }
        ctx.fill();
      }

      // Draw front hemisphere dots in 4 depth-alpha buckets
      const zoomDotScale = Math.min(1.25, Math.max(0.88, cam.zoom));
      const bucketAlphas = palette.isDark
        ? [0.34, 0.5, 0.68, 0.84]
        : [0.3, 0.46, 0.62, 0.78];
      const bucketRadii = [1.2, 1.45, 1.75, 2.05];
      for (let b = 0; b < 4; b += 1) {
        const arr = frontBuckets[b];
        if (arr.length === 0) continue;
        const rDot = bucketRadii[b] * zoomDotScale;
        ctx.fillStyle = rgba(frontColor, bucketAlphas[b]);
        ctx.beginPath();
        for (let i = 0; i < arr.length; i += 2) {
          const x = arr[i];
          const y = arr[i + 1];
          ctx.moveTo(x + rDot, y);
          ctx.arc(x, y, rDot, 0, Math.PI * 2);
        }
        ctx.fill();
      }

      // 5. 3D Great-Circle SLERP Arcs + Animated Flow Particles
      const hasAnyFlow = data.clusters.some((c) => c.activeConnections > 0);
      const maxFlowCount = Math.max(
        1,
        ...data.clusters.map((c) => c.activeConnections),
      );

      for (const cluster of data.clusters) {
        const isHighlighted =
          cluster.region.code === data.selectedRegionCode ||
          cluster.region.code === data.hoveredRegionCode;
        const isFlowActive = cluster.activeConnections > 0;

        const shouldDrawArc =
          data.mode === "flow"
            ? isFlowActive ||
              isHighlighted ||
              (!hasAnyFlow && cluster.hasSelectedNode)
            : cluster.hasSelectedNode ||
              isHighlighted ||
              data.clusters.length <= 14;

        if (!shouldDrawArc) continue;

        const destUnit: [number, number, number] = [
          cluster.unitX,
          cluster.unitY,
          cluster.unitZ,
        ];
        const dotAB = Math.max(
          -1,
          Math.min(
            1,
            ORIGIN_UNIT[0] * destUnit[0] +
              ORIGIN_UNIT[1] * destUnit[1] +
              ORIGIN_UNIT[2] * destUnit[2],
          ),
        );
        const angDist = Math.acos(dotAB);
        const arcPeak = 0.12 + Math.min(0.32, (angDist / Math.PI) * 0.36);

        const tier = clusterLatencyTier(
          cluster.bestDelay,
          cluster.aliveCount,
          cluster.unhealthyCount,
        );
        const arcRgb =
          data.mode === "flow" && isFlowActive
            ? paletteRgbs.download
            : parseColorRgb(tierColor(tier));

        const intensity = isFlowActive
          ? 0.45 + 0.55 * (cluster.activeConnections / maxFlowCount)
          : isHighlighted || cluster.hasSelectedNode
            ? 0.85
            : 0.32;

        const segments = 28;
        ctx.beginPath();
        let started = false;
        for (let s = 0; s <= segments; s += 1) {
          const t = s / segments;
          const pt = slerpUnit(ORIGIN_UNIT, destUnit, t);
          const alt = 1 + Math.sin(t * Math.PI) * arcPeak;
          const p = project3D(
            pt[0],
            pt[1],
            pt[2],
            cosLon,
            sinLon,
            cosLat,
            sinLat,
            cx,
            cy,
            radius,
            alt,
          );
          if (p.z > -0.25) {
            if (!started) {
              ctx.moveTo(p.sx, p.sy);
              started = true;
            } else {
              ctx.lineTo(p.sx, p.sy);
            }
          } else {
            started = false;
          }
        }
        ctx.strokeStyle = rgba(
          arcRgb,
          (isHighlighted ? 0.92 : intensity * 0.72) *
            (palette.isDark ? 1 : 0.9),
        );
        ctx.lineWidth = isHighlighted
          ? 2.2
          : isFlowActive
            ? 1.4 + (cluster.activeConnections / maxFlowCount) * 1.4
            : 1.15;
        ctx.stroke();

        // Animated glowing pulse particles along the arc
        const animateParticles =
          (data.mode === "flow" && (isFlowActive || cluster.hasSelectedNode)) ||
          isHighlighted ||
          cluster.hasSelectedNode;
        if (animateParticles) {
          const particleCount = isFlowActive
            ? Math.min(3, 1 + Math.floor(cluster.activeConnections / 4))
            : 1;
          const speed = isFlowActive
            ? 0.42 + (cluster.activeConnections / maxFlowCount) * 0.25
            : 0.32;
          const phaseOffset =
            (cluster.region.code.charCodeAt(0) * 0.17 +
              cluster.region.code.charCodeAt(1) * 0.29) %
            1;

          for (let k = 0; k < particleCount; k += 1) {
            const tHead =
              (elapsed * speed + phaseOffset + k / particleCount) % 1;
            const ptHead = slerpUnit(ORIGIN_UNIT, destUnit, tHead);
            const altHead = 1 + Math.sin(tHead * Math.PI) * arcPeak;
            const pHead = project3D(
              ptHead[0],
              ptHead[1],
              ptHead[2],
              cosLon,
              sinLon,
              cosLat,
              sinLat,
              cx,
              cy,
              radius,
              altHead,
            );
            if (pHead.z <= -0.1) continue;

            const tTail = Math.max(0, tHead - 0.08);
            const ptTail = slerpUnit(ORIGIN_UNIT, destUnit, tTail);
            const altTail = 1 + Math.sin(tTail * Math.PI) * arcPeak;
            const pTail = project3D(
              ptTail[0],
              ptTail[1],
              ptTail[2],
              cosLon,
              sinLon,
              cosLat,
              sinLat,
              cx,
              cy,
              radius,
              altTail,
            );

            const tailGrad = ctx.createLinearGradient(
              pTail.sx,
              pTail.sy,
              pHead.sx,
              pHead.sy,
            );
            tailGrad.addColorStop(0, rgba(arcRgb, 0));
            tailGrad.addColorStop(1, rgba(arcRgb, 0.95));
            ctx.strokeStyle = tailGrad;
            ctx.lineWidth = 2.6;
            ctx.beginPath();
            ctx.moveTo(pTail.sx, pTail.sy);
            ctx.lineTo(pHead.sx, pHead.sy);
            ctx.stroke();

            ctx.fillStyle = "#ffffff";
            ctx.beginPath();
            ctx.arc(pHead.sx, pHead.sy, 2.3, 0, Math.PI * 2);
            ctx.fill();
            ctx.fillStyle = rgba(arcRgb, 0.35);
            ctx.beginPath();
            ctx.arc(pHead.sx, pHead.sy, 5.5, 0, Math.PI * 2);
            ctx.fill();
          }
        }
      }

      // 6. Origin beacon (本机 / 路由器)
      const pOrigin = project3D(
        ORIGIN_UNIT[0],
        ORIGIN_UNIT[1],
        ORIGIN_UNIT[2],
        cosLon,
        sinLon,
        cosLat,
        sinLat,
        cx,
        cy,
        radius,
      );
      if (pOrigin.z > -0.05) {
        const pulse = (elapsed * 0.9) % 1;
        ctx.strokeStyle = rgba(paletteRgbs.origin, (1 - pulse) * 0.65);
        ctx.lineWidth = 1.4;
        ctx.beginPath();
        ctx.arc(pOrigin.sx, pOrigin.sy, 5 + pulse * 14, 0, Math.PI * 2);
        ctx.stroke();

        ctx.fillStyle = palette.origin;
        ctx.beginPath();
        ctx.arc(pOrigin.sx, pOrigin.sy, 4.2, 0, Math.PI * 2);
        ctx.fill();
        ctx.fillStyle = "#ffffff";
        ctx.beginPath();
        ctx.arc(pOrigin.sx, pOrigin.sy, 1.8, 0, Math.PI * 2);
        ctx.fill();
      }

      // 7. Region Beacons (sorted back-to-front by Z)
      const projectedList: Array<{
        cluster: RegionCluster;
        sx: number;
        sy: number;
        z: number;
      }> = [];
      for (const cluster of data.clusters) {
        const p = project3D(
          cluster.unitX,
          cluster.unitY,
          cluster.unitZ,
          cosLon,
          sinLon,
          cosLat,
          sinLat,
          cx,
          cy,
          radius,
        );
        if (p.z > -0.1) {
          projectedList.push({ cluster, sx: p.sx, sy: p.sy, z: p.z });
        }
      }
      projectedList.sort((a, b) => a.z - b.z);

      const hitList: ProjectedBeacon[] = [];
      const drawnLabels: Array<{ x: number; y: number }> = [];
      const hudSafeRight = isWide ? width - 270 : width - 14;

      for (const item of projectedList) {
        const { cluster, sx, sy, z } = item;
        const isSelected = cluster.region.code === data.selectedRegionCode;
        const isHovered = cluster.region.code === data.hoveredRegionCode;
        const tier = clusterLatencyTier(
          cluster.bestDelay,
          cluster.aliveCount,
          cluster.unhealthyCount,
        );
        const pinRgb = parseColorRgb(tierColor(tier));

        const basePinR =
          isSelected || isHovered
            ? 6.2
            : cluster.hasSelectedNode || cluster.activeConnections > 0
              ? 5.0
              : 3.8;
        const depthAlpha = Math.min(1, 0.35 + z * 0.75);

        if (isSelected || isHovered || cluster.hasSelectedNode) {
          const ringPulse = (elapsed * 1.1) % 1;
          ctx.strokeStyle = rgba(pinRgb, (1 - ringPulse) * 0.65 * depthAlpha);
          ctx.lineWidth = 1.5;
          ctx.beginPath();
          ctx.arc(sx, sy, basePinR + ringPulse * 11, 0, Math.PI * 2);
          ctx.stroke();
        }

        ctx.fillStyle = rgba(pinRgb, 0.28 * depthAlpha);
        ctx.beginPath();
        ctx.arc(sx, sy, basePinR + 3.5, 0, Math.PI * 2);
        ctx.fill();

        ctx.fillStyle = rgba(pinRgb, depthAlpha);
        ctx.beginPath();
        ctx.arc(sx, sy, basePinR, 0, Math.PI * 2);
        ctx.fill();

        ctx.fillStyle = rgba([255, 255, 255], 0.9 * depthAlpha);
        ctx.beginPath();
        ctx.arc(sx, sy, basePinR * 0.38, 0, Math.PI * 2);
        ctx.fill();

        hitList.push({
          code: cluster.region.code,
          sx,
          sy,
          z,
          radius: Math.max(14, basePinR + 10),
        });

        const shouldLabel =
          z > 0.25 &&
          (isSelected ||
            isHovered ||
            cluster.hasSelectedNode ||
            cluster.activeConnections > 0 ||
            drawnLabels.length < 7);

        if (shouldLabel) {
          const overlaps =
            !isSelected &&
            !isHovered &&
            drawnLabels.some(
              (l) => Math.abs(l.x - sx) < 64 && Math.abs(l.y - sy) < 22,
            );
          if (!overlaps) {
            const text = `${cluster.region.nameZh} ${cluster.nodes.length}`;
            ctx.font =
              isSelected || isHovered
                ? "600 11px system-ui, sans-serif"
                : "500 10.5px system-ui, sans-serif";
            const tw = ctx.measureText(text).width;
            const padX = 6;
            const boxW = tw + padX * 2;
            const boxH = 19;
            // Flip label to the left of the pin when near right-side HUD card or right edge
            const rightBx = sx + basePinR + 6;
            const bx =
              rightBx + boxW > hudSafeRight
                ? Math.max(8, sx - basePinR - 6 - boxW)
                : rightBx;
            const by = sy - boxH / 2;

            ctx.fillStyle = palette.labelBg;
            drawRoundedRect(ctx, bx, by, boxW, boxH, 6);
            ctx.fill();

            if (isSelected || isHovered) {
              ctx.strokeStyle = rgba(pinRgb, 0.75);
              ctx.lineWidth = 1;
              ctx.stroke();
            }

            ctx.fillStyle = palette.labelFg;
            ctx.textBaseline = "middle";
            ctx.fillText(text, bx + padX, sy + 0.5);
            drawnLabels.push({ x: sx, y: sy });
          }
        }
      }

      // Draw origin label if visible
      if (pOrigin.z > 0.25) {
        const label = data.originLabel;
        ctx.font = "600 10.5px system-ui, sans-serif";
        const tw = ctx.measureText(label).width;
        const bx = pOrigin.sx - tw / 2 - 6;
        const by = pOrigin.sy + 9;
        ctx.fillStyle = palette.labelBg;
        drawRoundedRect(ctx, bx, by, tw + 12, 18, 6);
        ctx.fill();
        ctx.fillStyle = palette.origin;
        ctx.textBaseline = "middle";
        ctx.fillText(label, bx + 6, by + 9.5);
      }

      projectedBeaconsRef.current = hitList;
      ctx.restore();

      if (!disposed && !document.hidden && renderDataRef.current.windowVisible) {
        rafId = requestAnimationFrame(drawFrame);
      } else {
        rafId = 0;
      }
    };

    const startLoop = () => {
      if (
        disposed ||
        document.hidden ||
        !renderDataRef.current.windowVisible ||
        rafId !== 0
      ) {
        return;
      }
      lastTs = performance.now();
      rafId = requestAnimationFrame(drawFrame);
    };

    const stopLoop = () => {
      if (rafId !== 0) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
    };

    loopControlRef.current = { start: startLoop, stop: stopLoop };

    const handleVisibilityChange = () => {
      if (document.hidden) {
        stopLoop();
      } else {
        startLoop();
      }
    };

    // Wheel zoom: always allow Ctrl/Meta pinch; for plain wheel, release scroll at zoom boundaries
    const handleWheel = (e: WheelEvent) => {
      const isPinch = e.ctrlKey || e.metaKey;
      if (!isPinch && Math.abs(e.deltaX) > Math.abs(e.deltaY)) return;

      const factor = isPinch ? 0.0085 : 0.0016;
      const rawStep = -e.deltaY * factor;
      const clampedStep = Math.max(-0.22, Math.min(0.22, rawStep));
      const cur = camRef.current.targetZoom;
      const next = Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, cur + clampedStep));

      if (!isPinch && Math.abs(next - cur) < 0.0005) {
        // Already at min/max zoom boundary — let outer page scroll naturally
        return;
      }

      e.preventDefault();
      camRef.current.targetZoom = next;
    };

    canvas.addEventListener("wheel", handleWheel, { passive: false });
    document.addEventListener("visibilitychange", handleVisibilityChange);
    startLoop();

    return () => {
      disposed = true;
      stopLoop();
      loopControlRef.current = null;
      canvas.removeEventListener("wheel", handleWheel);
      document.removeEventListener("visibilitychange", handleVisibilityChange);
      resizeObserver.disconnect();
      themeObserver.disconnect();
    };
  }, []);

  // Pointer interaction handlers
  const findBeaconAt = (clientX: number, clientY: number): string | null => {
    const canvas = canvasRef.current;
    if (!canvas) return null;
    const rect = canvas.getBoundingClientRect();
    const x = clientX - rect.left;
    const y = clientY - rect.top;
    const beacons = projectedBeaconsRef.current;
    for (let i = beacons.length - 1; i >= 0; i -= 1) {
      const b = beacons[i];
      const dx = x - b.sx;
      const dy = y - b.sy;
      if (dx * dx + dy * dy <= b.radius * b.radius) {
        return b.code;
      }
    }
    return null;
  };

  const getPinchDistance = (): number => {
    const pts = Array.from(activePointersRef.current.values());
    if (pts.length < 2) return 0;
    return Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y);
  };

  const handlePointerDown = (e: React.PointerEvent<HTMLCanvasElement>) => {
    // Ignore right-click / middle-click on mouse
    if (e.pointerType === "mouse" && e.button !== 0) return;

    e.currentTarget.setPointerCapture(e.pointerId);
    activePointersRef.current.set(e.pointerId, { x: e.clientX, y: e.clientY });

    const cam = camRef.current;
    cam.targetLon = null;
    cam.targetLat = null;
    cam.velLon = 0;
    cam.velLat = 0;

    if (activePointersRef.current.size >= 2) {
      cam.pinchDist = getPinchDistance();
      cam.dragMoved = true;
      cam.dragging = false;
      setIsDragging(false);
      return;
    }

    cam.dragging = true;
    cam.dragMoved = false;
    cam.lastX = e.clientX;
    cam.lastY = e.clientY;
    setIsDragging(true);
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLCanvasElement>) => {
    const cam = camRef.current;
    if (activePointersRef.current.has(e.pointerId)) {
      activePointersRef.current.set(e.pointerId, {
        x: e.clientX,
        y: e.clientY,
      });
    }

    if (activePointersRef.current.size >= 2) {
      const nextDist = getPinchDistance();
      if (cam.pinchDist > 8 && nextDist > 8) {
        const ratio = nextDist / cam.pinchDist;
        cam.targetZoom = Math.max(
          MIN_ZOOM,
          Math.min(MAX_ZOOM, cam.targetZoom * ratio),
        );
      }
      cam.pinchDist = nextDist;
      cam.dragMoved = true;
      return;
    }

    if (cam.dragging) {
      const dx = e.clientX - cam.lastX;
      const dy = e.clientY - cam.lastY;
      if (Math.abs(dx) > 2 || Math.abs(dy) > 2) {
        cam.dragMoved = true;
      }
      const sensitivity = 0.34 / cam.zoom;
      const dLon = -dx * sensitivity;
      const dLat = dy * sensitivity;
      cam.rotLon = normalizeLon(cam.rotLon + dLon);
      cam.rotLat = Math.max(-62, Math.min(62, cam.rotLat + dLat));
      cam.velLon = dLon * 0.65;
      cam.velLat = dLat * 0.65;
      cam.lastX = e.clientX;
      cam.lastY = e.clientY;
      return;
    }

    const hit = findBeaconAt(e.clientX, e.clientY);
    setHoveredRegionCode((prev) => (prev === hit ? prev : hit));
  };

  const handlePointerUp = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
    activePointersRef.current.delete(e.pointerId);

    const cam = camRef.current;
    if (activePointersRef.current.size < 2) {
      cam.pinchDist = 0;
    }

    if (activePointersRef.current.size === 1) {
      const remaining = Array.from(activePointersRef.current.values())[0];
      cam.dragging = true;
      cam.lastX = remaining.x;
      cam.lastY = remaining.y;
      setIsDragging(true);
      return;
    }

    const wasClick = !cam.dragMoved;
    cam.dragging = false;
    setIsDragging(false);

    if (wasClick) {
      const hit = findBeaconAt(e.clientX, e.clientY);
      if (hit) {
        setSelectedRegionCode(hit);
        const found = clusters.find((c) => c.region.code === hit);
        if (found) focusRegion(found);
      } else {
        setSelectedRegionCode(null);
      }
    }
  };

  const handlePointerLeave = () => {
    if (!camRef.current.dragging) {
      setHoveredRegionCode(null);
    }
  };

  return (
    <div className="globe-view-root">
      {/* Main 3D Stage Card */}
      <section className="card globe-stage-card" aria-label="3D 粒子流量地球仪">
        {/* Top Overlay Bar */}
        <div className="globe-top-bar">
          <div className="globe-top-left">
            <div
              className="globe-mode-switch"
              role="tablist"
              aria-label="地球仪显示模式"
            >
              <button
                type="button"
                role="tab"
                aria-selected={mode === "flow"}
                className={`globe-mode-btn ${mode === "flow" ? "active" : ""}`}
                onClick={() => setMode("flow")}
              >
                <Sparkles size={13} />
                <span>实时流向</span>
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={mode === "distribution"}
                className={`globe-mode-btn ${mode === "distribution" ? "active" : ""}`}
                onClick={() => setMode("distribution")}
              >
                <Compass size={13} />
                <span>节点分布</span>
              </button>
            </div>

            {groupOptions.length > 0 && (
              <div className="globe-group-select">
                <SelectMenu
                  value={effectiveGroupKey}
                  options={groupOptions}
                  onChange={(val) => {
                    setSelectedGroupName(val);
                    setSelectedRegionCode(null);
                  }}
                  ariaLabel="选择策略组"
                  compact
                />
              </div>
            )}
          </div>

          <div className="globe-top-right">
            {running && traffic && (
              <div className="globe-live-pill mono" title="当前全局实时速率">
                <span className="globe-live-dot" />
                <span>↓ {formatRate(traffic.down, true)}</span>
                <span className="globe-live-sep">·</span>
                <span>↑ {formatRate(traffic.up, true)}</span>
              </div>
            )}
            <div className="globe-controls">
              <button
                type="button"
                className="globe-icon-btn"
                title={autoRotate ? "暂停自转" : "开启自转"}
                onClick={() => setAutoRotate((v) => !v)}
              >
                {autoRotate ? <Pause size={14} /> : <Play size={14} />}
              </button>
              <button
                type="button"
                className="globe-icon-btn"
                title="放大"
                onClick={() => handleZoomStep(0.18)}
              >
                <ZoomIn size={14} />
              </button>
              <button
                type="button"
                className="globe-icon-btn"
                title="缩小"
                onClick={() => handleZoomStep(-0.18)}
              >
                <ZoomOut size={14} />
              </button>
              <button
                type="button"
                className="globe-icon-btn"
                title="重置视角"
                onClick={handleResetView}
              >
                <RotateCcw size={14} />
              </button>
            </div>
          </div>
        </div>

        {/* Interactive 3D Canvas Stage */}
        <div className="globe-canvas-wrap">
          <div className="globe-canvas-box" ref={canvasBoxRef}>
            <canvas
              ref={canvasRef}
              className={`globe-canvas ${isDragging ? "dragging" : hoveredRegionCode ? "hovering" : ""}`}
              onPointerDown={handlePointerDown}
              onPointerMove={handlePointerMove}
              onPointerUp={handlePointerUp}
              onPointerCancel={handlePointerUp}
              onPointerLeave={handlePointerLeave}
            />
          </div>

          {/* Floating Glass HUD Card */}
          <aside className="globe-hud-card" aria-label="区域与流量详情">
            {inspectedCluster ? (
              <>
                <div className="globe-hud-head">
                  <div className="globe-hud-title">
                    <span className="globe-hud-flag">
                      {inspectedCluster.region.flag}
                    </span>
                    <span>{inspectedCluster.region.nameZh}</span>
                    <span className="badge badge-neutral mono">
                      {inspectedCluster.region.code}
                    </span>
                  </div>
                  {selectedRegionCode && (
                    <button
                      type="button"
                      className="globe-hud-clear"
                      onClick={() => setSelectedRegionCode(null)}
                    >
                      查看全球
                    </button>
                  )}
                </div>

                <div className="globe-hud-stats">
                  <div className="globe-hud-stat">
                    <span className="globe-hud-label">节点数</span>
                    <span className="globe-hud-val mono">
                      {inspectedCluster.nodes.length}
                    </span>
                  </div>
                  <div className="globe-hud-stat">
                    <span className="globe-hud-label">最优延迟</span>
                    <span
                      className="globe-hud-val mono"
                      style={{ color: tierColor(inspectedTier) }}
                    >
                      {inspectedCluster.bestDelay
                        ? `${inspectedCluster.bestDelay} ms`
                        : inspectedCluster.unhealthyCount > 0
                          ? "超时"
                          : "未测速"}
                    </span>
                  </div>
                  <div className="globe-hud-stat">
                    <span className="globe-hud-label">活跃连接</span>
                    <span className="globe-hud-val mono">
                      {inspectedCluster.activeConnections}
                    </span>
                  </div>
                  <div className="globe-hud-stat">
                    <span className="globe-hud-label">累计流量</span>
                    <span className="globe-hud-val mono">
                      {formatBytes(inspectedCluster.activeBytes)}
                    </span>
                  </div>
                </div>

                {canSelectInGroup && activeGroup && inspectedCluster.bestNode && (
                  <button
                    type="button"
                    className="btn btn-primary btn-sm globe-hud-action"
                    disabled={!running}
                    onClick={() =>
                      onSelectProxy(
                        activeGroup.name,
                        inspectedCluster.bestNode!.name,
                      )
                    }
                  >
                    <Zap size={13} />
                    <span>
                      切换最优：
                      {splitNodePrefix(inspectedCluster.bestNode.name).label}
                    </span>
                  </button>
                )}
              </>
            ) : (
              <>
                <div className="globe-hud-head">
                  <div className="globe-hud-title">
                    <Activity size={14} style={{ color: "var(--primary)" }} />
                    <span>全球节点态势</span>
                  </div>
                  <span className="badge badge-neutral mono">
                    {clusters.length} 区域
                  </span>
                </div>

                <div className="globe-hud-stats">
                  <div className="globe-hud-stat">
                    <span className="globe-hud-label">物理节点</span>
                    <span className="globe-hud-val mono">
                      {physicalNodes.length}
                    </span>
                  </div>
                  <div className="globe-hud-stat">
                    <span className="globe-hud-label">
                      {activeGroup ? "分组连接" : "代理连接"}
                    </span>
                    <span
                      className="globe-hud-val mono"
                      title={
                        activeGroup &&
                        activeConnStats.totalProxyConns !==
                          activeConnStats.scopedProxyConns
                          ? `全局代理连接：${activeConnStats.totalProxyConns}`
                          : undefined
                      }
                    >
                      {activeConnStats.scopedProxyConns}
                    </span>
                  </div>
                </div>

                {activeExitName && (
                  <div className="globe-hud-current">
                    <span className="globe-hud-label">当前出口</span>
                    <span className="globe-hud-exit" title={activeExitName}>
                      {activeExitName}
                    </span>
                  </div>
                )}

                <div className="globe-hud-hint">
                  拖拽旋转 · 滚轮/双指缩放 · 点击光点聚焦
                </div>
              </>
            )}
          </aside>

          {/* Bottom-left Quick Region Chips */}
          {clusters.length > 0 && (
            <div className="globe-region-chips" aria-label="快捷区域聚焦">
              {clusters.slice(0, 8).map((c) => {
                const active = selectedRegionCode === c.region.code;
                return (
                  <button
                    key={c.region.code}
                    type="button"
                    className={`globe-region-chip ${active ? "active" : ""}`}
                    onClick={() => {
                      if (active) {
                        setSelectedRegionCode(null);
                      } else {
                        setSelectedRegionCode(c.region.code);
                        focusRegion(c);
                      }
                    }}
                  >
                    <span>{c.region.flag}</span>
                    <span>{c.region.nameZh}</span>
                    <span className="mono" style={{ opacity: 0.72 }}>
                      {c.nodes.length}
                    </span>
                  </button>
                );
              })}
            </div>
          )}
        </div>
      </section>

      {/* Bottom Filtered Node Strip */}
      <section className="card globe-nodes-card" aria-label="区域节点快捷切换">
        <div className="globe-nodes-head">
          <div className="globe-nodes-title">
            <span>
              {selectedRegionCode && inspectedCluster
                ? `${inspectedCluster.region.flag} ${inspectedCluster.region.nameZh} 节点`
                : `${activeGroup?.name || "全部"} 物理节点`}
            </span>
            <span className="badge badge-neutral mono">
              {displayedNodes.length}
            </span>
            {activeGroup && !canSelectInGroup && (
              <span className="badge badge-neutral">
                {activeGroup.groupType} 自动调度
              </span>
            )}
          </div>
          {selectedRegionCode && (
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={() => setSelectedRegionCode(null)}
            >
              显示全部区域
            </button>
          )}
        </div>

        {displayedNodes.length === 0 ? (
          <div className="globe-nodes-empty">
            {physicalNodes.length === 0
              ? "当前策略组暂无可识别的物理节点。"
              : "没有匹配当前搜索条件的节点。"}
          </div>
        ) : (
          <div className="globe-nodes-grid">
            {displayedNodes.map((node) => {
              const isSelected = activeExitName === node.name;
              const isTesting = testingNodes.has(node.name);
              const connInfo = activeConnStats.byNode.get(node.name);
              const { label } = splitNodePrefix(node.name);
              const geoFlag = detectNodeGeoRegion(node.name)?.flag;
              const isAlive = node.alive !== false;
              const clickable = canSelectInGroup && Boolean(activeGroup) && running;

              return (
                <div
                  key={node.name}
                  className={`globe-node-tile ${isSelected ? "selected" : ""} ${clickable ? "clickable" : ""}`}
                  onClick={
                    clickable
                      ? () => onSelectProxy(activeGroup!.name, node.name)
                      : undefined
                  }
                  role={clickable ? "button" : undefined}
                  tabIndex={clickable ? 0 : undefined}
                  onKeyDown={
                    clickable
                      ? (e) => {
                          if (e.key === "Enter" || e.key === " ") {
                            e.preventDefault();
                            onSelectProxy(activeGroup!.name, node.name);
                          }
                        }
                      : undefined
                  }
                >
                  <div className="globe-node-top">
                    <span className="globe-node-name" title={node.name}>
                      {geoFlag && !label.includes(geoFlag) && (
                        <span className="globe-node-flag">{geoFlag}</span>
                      )}
                      <span>{label}</span>
                    </span>
                    <span
                      className={`${delayBadgeClass(node.delay, isAlive)} mono`}
                    >
                      {isTesting
                        ? "测速中"
                        : node.delay && node.delay > 0
                          ? `${node.delay} ms`
                          : !isAlive
                            ? "超时"
                            : "—"}
                    </span>
                  </div>

                  <div className="globe-node-foot">
                    <span className="globe-node-type mono">
                      {node.nodeType}
                      {connInfo ? ` · ${connInfo.count} 连接` : ""}
                    </span>
                    <div className="globe-node-actions">
                      <button
                        type="button"
                        className="globe-mini-btn"
                        title="测速"
                        disabled={!running || isTesting}
                        onClick={(e) => {
                          e.stopPropagation();
                          onTestSingle(node.name);
                        }}
                      >
                        <Zap size={12} />
                      </button>
                      {onProbeNode && (
                        <button
                          type="button"
                          className="globe-mini-btn"
                          title="探测出口与解锁"
                          disabled={!running}
                          onClick={(e) => {
                            e.stopPropagation();
                            onProbeNode(node.name);
                          }}
                        >
                          <ShieldCheck size={12} />
                        </button>
                      )}
                    </div>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </section>
    </div>
  );
}
