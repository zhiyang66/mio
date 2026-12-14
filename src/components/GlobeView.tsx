import { useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  Check,
  ChevronLeft,
  ChevronRight,
  Globe2,
  Loader2,
  Pause,
  Play,
  RotateCcw,
  Rss,
  ShieldCheck,
  Zap,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import worldGlobeGeo from "../data/worldGlobeGeo.json";
import { formatBytes, formatRate } from "../lib/format";
import { detectNodeGeoRegion, type GeoRegionSpec } from "../lib/geoNodes";
import {
  clusterLatencyTier,
  delayBadgeClass,
  getNodeHealthStatus,
  isPhysicalNode,
  splitNodePrefix,
  tierColor,
  type LatencyTier,
  type NodeHealthStatus,
} from "../lib/proxyNodes";
import { SelectMenu, type SelectOption } from "./SelectMenu";
import type {
  ConnectionsSnapshot,
  ProxiesOverview,
  ProxyGroupItem,
  ProxyNodeItem,
  RuntimeMode,
  Subscription,
  TrafficSnapshot,
} from "../types";

export interface GlobeViewProps {
  proxies: ProxiesOverview;
  subscriptions: Subscription[];
  running: boolean;
  windowVisible?: boolean;
  runtimeMode?: RuntimeMode;
  connections?: ConnectionsSnapshot;
  traffic?: TrafficSnapshot;
  searchQuery: string;
  testingNodes: Set<string>;
  healthTestProgress: { done: number; total: number } | null;
  onTestAllHealth: (targetNames?: string[]) => void;
  onSelectProxy: (group: string, name: string) => void;
  onTestSingle: (name: string) => void;
  onProbeNode?: (nodeName: string) => void;
  onGoSubscriptions: () => void;
}

type StatusFilter = "all" | NodeHealthStatus;
type SortMode = "delay" | "status" | "name";

interface RegionCluster {
  region: GeoRegionSpec;
  nodes: ProxyNodeItem[];
  bestNode: ProxyNodeItem | null;
  bestDelay: number | null;
  aliveCount: number;
  unhealthyCount: number;
  untestedCount: number;
  activeConnections: number;
  activeBytes: number;
  hasSelectedNode: boolean;
  tier: LatencyTier;
  unitX: number;
  unitY: number;
  unitZ: number;
}

interface GlobeThemeStyle {
  isDark: boolean;
  stageBg: string;
  haloInner: string;
  haloOuter: string;
  shadowColor: string;
  oceanHighlight: string;
  oceanMid: string;
  oceanEdge: string;
  graticule: string;
  equator: string;
  landFill: string;
  landStroke: string;
  rimGlow: string;
  rimStroke: string;
  specularColor: string;
  terminatorColor: string;
  origin: string;
  primary: string;
  download: string;
  labelBg: string;
  labelFg: string;
  labelBorder: string;
  pinHalo: string;
}

interface ProjectedBeacon {
  code: string;
  sx: number;
  sy: number;
  z: number;
  radius: number;
}

interface ProjectedLabelHit {
  code: string;
  x1: number;
  y1: number;
  x2: number;
  y2: number;
}

interface ProjectedCountryHit {
  code: string;
  minX: number;
  minY: number;
  maxX: number;
  maxY: number;
  rings: number[][];
}

function hasFlagEmoji(text: string): boolean {
  return /[\u{1F1E6}-\u{1F1FF}]{2}/u.test(text);
}

function pointInRing(px: number, py: number, ring: number[]): boolean {
  let inside = false;
  const n = ring.length;
  for (let i = 0, j = n - 2; i < n; j = i, i += 2) {
    const xi = ring[i];
    const yi = ring[i + 1];
    const xj = ring[j];
    const yj = ring[j + 1];
    const intersect =
      yi > py !== yj > py &&
      px < ((xj - xi) * (py - yi)) / (yj - yi + 1e-12) + xi;
    if (intersect) inside = !inside;
  }
  return inside;
}

interface PrecomputedCountry {
  id: string;
  rings: Float32Array[]; // [ux0, uy0, uz0, ...]
  cx: number;
  cy: number;
  cz: number;
  sinBound: number; // bounding cone sin(maxAngle) for fast back-face culling
}

const DEG2RAD = Math.PI / 180;
const ORIGIN_LON = 106.5;
const ORIGIN_LAT = 33.0;
const DEFAULT_ROT_LON = 108;
const DEFAULT_ROT_LAT = 22;
const MIN_ZOOM = 0.78;
const MAX_ZOOM = 1.95;
const ALL_NODES_KEY = "__all__";

function lonLatToUnit(lonDeg: number, latDeg: number): [number, number, number] {
  const phi = latDeg * DEG2RAD;
  const lam = lonDeg * DEG2RAD;
  const cosPhi = Math.cos(phi);
  return [cosPhi * Math.sin(lam), -Math.sin(phi), cosPhi * Math.cos(lam)];
}

const ORIGIN_UNIT = lonLatToUnit(ORIGIN_LON, ORIGIN_LAT);

// Precompute 3D unit-sphere coordinates + bounding cones for all 176 Natural Earth countries once
const PRECOMPUTED_COUNTRIES: PrecomputedCountry[] = (() => {
  const scale = worldGlobeGeo.scale || 10;
  const raw = worldGlobeGeo.countries as Array<{ id: string; r: number[][] }>;
  const out: PrecomputedCountry[] = [];

  for (let c = 0; c < raw.length; c += 1) {
    const item = raw[c];
    const rings: Float32Array[] = [];
    let sx = 0;
    let sy = 0;
    let sz = 0;
    let vCount = 0;

    for (let r = 0; r < item.r.length; r += 1) {
      const flat = item.r[r];
      const n = flat.length / 2;
      if (n < 3) continue;
      const arr = new Float32Array(n * 3);
      for (let i = 0; i < n; i += 1) {
        const [ux, uy, uz] = lonLatToUnit(
          flat[i * 2] / scale,
          flat[i * 2 + 1] / scale,
        );
        arr[i * 3] = ux;
        arr[i * 3 + 1] = uy;
        arr[i * 3 + 2] = uz;
        sx += ux;
        sy += uy;
        sz += uz;
        vCount += 1;
      }
      rings.push(arr);
    }

    if (rings.length === 0 || vCount === 0) continue;
    const clen = Math.hypot(sx, sy, sz) || 1;
    const cx = sx / clen;
    const cy = sy / clen;
    const cz = sz / clen;

    let minDot = 1;
    for (const ring of rings) {
      for (let i = 0; i < ring.length; i += 3) {
        const d = ring[i] * cx + ring[i + 1] * cy + ring[i + 2] * cz;
        if (d < minDot) minDot = d;
      }
    }
    const maxAngle = Math.acos(Math.max(-1, Math.min(1, minDot)));
    // Add small safety margin (0.04 rad)
    const sinBound = Math.sin(Math.min(Math.PI / 2, maxAngle + 0.04));

    out.push({ id: item.id, rings, cx, cy, cz, sinBound });
  }

  return out;
})();

// Precompute 30-deg latitude & longitude graticule arcs on the unit sphere
const GRATICULE_CURVES: Array<{ pts: Float32Array; isEquator: boolean }> = (() => {
  const curves: Array<{ pts: Float32Array; isEquator: boolean }> = [];
  for (const lat of [-60, -30, 0, 30, 60]) {
    const steps = 72;
    const pts = new Float32Array((steps + 1) * 3);
    for (let i = 0; i <= steps; i += 1) {
      const lon = -180 + (i / steps) * 360;
      const [ux, uy, uz] = lonLatToUnit(lon, lat);
      pts[i * 3] = ux;
      pts[i * 3 + 1] = uy;
      pts[i * 3 + 2] = uz;
    }
    curves.push({ pts, isEquator: lat === 0 });
  }
  for (let lon = -150; lon <= 180; lon += 30) {
    const steps = 48;
    const pts = new Float32Array((steps + 1) * 3);
    for (let i = 0; i <= steps; i += 1) {
      const lat = -78 + (i / steps) * 156;
      const [ux, uy, uz] = lonLatToUnit(lon, lat);
      pts[i * 3] = ux;
      pts[i * 3 + 1] = uy;
      pts[i * 3 + 2] = uz;
    }
    curves.push({ pts, isEquator: false });
  }
  return curves;
})();

function readGlobeThemeStyle(): GlobeThemeStyle {
  const root = document.documentElement;
  const style = getComputedStyle(root);
  const pick = (name: string, fallback: string) =>
    style.getPropertyValue(name).trim() || fallback;

  const themeAttr = (root.getAttribute("data-theme") || "light").toLowerCase();
  const themeMode = root.getAttribute("data-theme-mode");
  const isDark =
    themeMode === "dark" ||
    (themeMode !== "light" && root.classList.contains("dark"));

  const primary = pick("--primary", isDark ? "#60a5fa" : "#0057c0");
  const download = pick("--download", isDark ? "#38bdf8" : "#1d6fe8");
  const origin = pick("--map-origin-color", isDark ? "#38bdf8" : "#1d6fe8");
  const labelBg = pick(
    "--map-label-bg",
    isDark ? "rgba(10, 17, 30, 0.88)" : "rgba(255, 255, 255, 0.92)",
  );
  const labelFg = pick("--map-label-fg", isDark ? "#e2e8f0" : "#0f172a");

  if (themeAttr === "aurora") {
    return {
      isDark: true,
      stageBg: "transparent",
      haloInner: "rgba(45, 212, 191, 0.22)",
      haloOuter: "rgba(14, 165, 233, 0)",
      shadowColor: "rgba(2, 10, 16, 0.52)",
      oceanHighlight: "#133a4b",
      oceanMid: "#091e2c",
      oceanEdge: "#040e16",
      graticule: "rgba(148, 226, 213, 0.08)",
      equator: "rgba(45, 212, 191, 0.22)",
      landFill: "#1a4d60",
      landStroke: "rgba(94, 234, 212, 0.34)",
      rimGlow: "rgba(45, 212, 191, 0.28)",
      rimStroke: "rgba(94, 234, 212, 0.42)",
      specularColor: "rgba(204, 251, 241, 0.14)",
      terminatorColor: "rgba(2, 8, 16, 0.44)",
      origin: "#2dd4bf",
      primary,
      download,
      labelBg,
      labelFg,
      labelBorder: "rgba(94, 234, 212, 0.22)",
      pinHalo: "#061520",
    };
  }

  if (themeAttr === "midnight") {
    return {
      isDark: true,
      stageBg: "transparent",
      haloInner: "rgba(167, 139, 250, 0.22)",
      haloOuter: "rgba(99, 102, 241, 0)",
      shadowColor: "rgba(5, 4, 18, 0.56)",
      oceanHighlight: "#26215a",
      oceanMid: "#131033",
      oceanEdge: "#08061a",
      graticule: "rgba(196, 181, 253, 0.08)",
      equator: "rgba(167, 139, 250, 0.22)",
      landFill: "#332c70",
      landStroke: "rgba(196, 181, 253, 0.34)",
      rimGlow: "rgba(167, 139, 250, 0.28)",
      rimStroke: "rgba(196, 181, 253, 0.42)",
      specularColor: "rgba(237, 233, 254, 0.13)",
      terminatorColor: "rgba(4, 3, 14, 0.46)",
      origin: "#a78bfa",
      primary,
      download,
      labelBg,
      labelFg,
      labelBorder: "rgba(196, 181, 253, 0.22)",
      pinHalo: "#0c0a24",
    };
  }

  if (isDark) {
    return {
      isDark: true,
      stageBg: "transparent",
      haloInner: "rgba(59, 130, 246, 0.22)",
      haloOuter: "rgba(59, 130, 246, 0)",
      shadowColor: "rgba(3, 7, 18, 0.55)",
      oceanHighlight: "#1b2f52",
      oceanMid: "#0d182e",
      oceanEdge: "#060c19",
      graticule: "rgba(148, 163, 184, 0.085)",
      equator: "rgba(96, 165, 250, 0.22)",
      landFill: "#253c63",
      landStroke: "rgba(147, 197, 253, 0.32)",
      rimGlow: "rgba(96, 165, 250, 0.26)",
      rimStroke: "rgba(147, 197, 253, 0.4)",
      specularColor: "rgba(219, 234, 254, 0.12)",
      terminatorColor: "rgba(3, 7, 18, 0.44)",
      origin,
      primary,
      download,
      labelBg,
      labelFg,
      labelBorder: "rgba(148, 163, 184, 0.22)",
      pinHalo: "#091120",
    };
  }

  if (themeAttr === "sakura") {
    return {
      isDark: false,
      stageBg: "transparent",
      haloInner: "rgba(219, 39, 119, 0.1)",
      haloOuter: "rgba(219, 39, 119, 0)",
      shadowColor: "rgba(120, 50, 40, 0.13)",
      oceanHighlight: "#fcf2ef",
      oceanMid: "#f2dcd6",
      oceanEdge: "#e2c0b7",
      graticule: "rgba(157, 23, 77, 0.06)",
      equator: "rgba(219, 39, 119, 0.15)",
      landFill: "#fffefd",
      landStroke: "rgba(162, 106, 100, 0.42)",
      rimGlow: "rgba(255, 255, 255, 0.4)",
      rimStroke: "rgba(190, 24, 93, 0.16)",
      specularColor: "rgba(255, 255, 255, 0.45)",
      terminatorColor: "rgba(120, 45, 50, 0.065)",
      origin: "#db2777",
      primary,
      download,
      labelBg,
      labelFg,
      labelBorder: "rgba(120, 50, 40, 0.12)",
      pinHalo: "#ffffff",
    };
  }

  if (themeAttr === "mist") {
    return {
      isDark: false,
      stageBg: "transparent",
      haloInner: "rgba(29, 111, 232, 0.11)",
      haloOuter: "rgba(29, 111, 232, 0)",
      shadowColor: "rgba(30, 64, 120, 0.14)",
      oceanHighlight: "#e9f3fe",
      oceanMid: "#cee1f7",
      oceanEdge: "#b3ccef",
      graticule: "rgba(30, 64, 120, 0.06)",
      equator: "rgba(29, 111, 232, 0.15)",
      landFill: "#ffffff",
      landStroke: "rgba(92, 120, 160, 0.42)",
      rimGlow: "rgba(255, 255, 255, 0.42)",
      rimStroke: "rgba(29, 111, 232, 0.16)",
      specularColor: "rgba(255, 255, 255, 0.46)",
      terminatorColor: "rgba(25, 55, 105, 0.065)",
      origin,
      primary,
      download,
      labelBg,
      labelFg,
      labelBorder: "rgba(30, 64, 120, 0.12)",
      pinHalo: "#ffffff",
    };
  }

  // Default Light: Porcelain & Glacier Studio Globe
  return {
    isDark: false,
    stageBg: "transparent",
    haloInner: "rgba(29, 111, 232, 0.1)",
    haloOuter: "rgba(29, 111, 232, 0)",
    shadowColor: "rgba(15, 23, 42, 0.13)",
    oceanHighlight: "#eaf2fd",
    oceanMid: "#d4e3f7",
    oceanEdge: "#bcd2ef",
    graticule: "rgba(51, 65, 85, 0.06)",
    equator: "rgba(29, 111, 232, 0.15)",
    landFill: "#ffffff",
    landStroke: "rgba(90, 114, 148, 0.42)",
    rimGlow: "rgba(255, 255, 255, 0.42)",
    rimStroke: "rgba(30, 64, 120, 0.14)",
    specularColor: "rgba(255, 255, 255, 0.46)",
    terminatorColor: "rgba(30, 58, 110, 0.06)",
    origin,
    primary,
    download,
    labelBg,
    labelFg,
    labelBorder: "rgba(15, 23, 42, 0.1)",
    pinHalo: "#ffffff",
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

interface ClippedVert {
  x: number;
  y: number;
  limb: boolean;
  out?: boolean;
}

// Reusable scratch buffers for zero-GC-pressure spherical polygon clipping
const scratchX: number[] = [];
const scratchY: number[] = [];
const scratchZ: number[] = [];
const scratchClipped: ClippedVert[] = [];

/**
 * Projects a spherical polygon ring onto the orthographic front hemisphere (z >= 0),
 * clipping horizon-straddling edges smoothly onto the sphere's circular limb.
 * Returns true if any part of the ring was added to the current canvas path.
 */
function traceSphericalRing(
  ctx: CanvasRenderingContext2D,
  ring: Float32Array,
  cosLon: number,
  sinLon: number,
  cosLat: number,
  sinLat: number,
  cx: number,
  cy: number,
  radius: number,
  outScreenRings?: number[][],
): boolean {
  const n = ring.length / 3;
  scratchX.length = n;
  scratchY.length = n;
  scratchZ.length = n;

  let frontCount = 0;
  for (let i = 0; i < n; i += 1) {
    const ux = ring[i * 3];
    const uy = ring[i * 3 + 1];
    const uz = ring[i * 3 + 2];
    const x1 = ux * cosLon - uz * sinLon;
    const z1 = ux * sinLon + uz * cosLon;
    const y2 = uy * cosLat + z1 * sinLat;
    const z2 = -uy * sinLat + z1 * cosLat;
    scratchX[i] = x1;
    scratchY[i] = y2;
    scratchZ[i] = z2;
    if (z2 >= 0) frontCount += 1;
  }

  if (frontCount === 0) return false;

  // Fast path: entire ring is strictly on the front hemisphere
  if (frontCount === n) {
    const poly: number[] | null = outScreenRings ? [] : null;
    const x0 = cx + scratchX[0] * radius;
    const y0 = cy + scratchY[0] * radius;
    ctx.moveTo(x0, y0);
    if (poly) poly.push(x0, y0);
    for (let i = 1; i < n; i += 1) {
      const px = cx + scratchX[i] * radius;
      const py = cy + scratchY[i] * radius;
      ctx.lineTo(px, py);
      if (poly) poly.push(px, py);
    }
    ctx.closePath();
    if (poly && poly.length >= 6) outScreenRings!.push(poly);
    return true;
  }

  // Horizon-straddling ring: clip against z >= 0 and bridge exits/entries along the circular limb
  scratchClipped.length = 0;
  for (let i = 0; i < n; i += 1) {
    const next = i + 1 === n ? 0 : i + 1;
    const az = scratchZ[i];
    const bz = scratchZ[next];
    const af = az >= 0;
    const bf = bz >= 0;

    if (af && bf) {
      scratchClipped.push({ x: scratchX[next], y: scratchY[next], limb: false });
    } else if (af && !bf) {
      const t = az / (az - bz);
      const ix = scratchX[i] + (scratchX[next] - scratchX[i]) * t;
      const iy = scratchY[i] + (scratchY[next] - scratchY[i]) * t;
      const len = Math.hypot(ix, iy) || 1;
      scratchClipped.push({ x: ix / len, y: iy / len, limb: true, out: true });
    } else if (!af && bf) {
      const t = az / (az - bz);
      const ix = scratchX[i] + (scratchX[next] - scratchX[i]) * t;
      const iy = scratchY[i] + (scratchY[next] - scratchY[i]) * t;
      const len = Math.hypot(ix, iy) || 1;
      scratchClipped.push({ x: ix / len, y: iy / len, limb: true, out: false });
      scratchClipped.push({ x: scratchX[next], y: scratchY[next], limb: false });
    }
  }

  const m = scratchClipped.length;
  if (m < 3) return false;

  const poly: number[] | null = outScreenRings ? [] : null;
  const first = scratchClipped[0];
  const fx = cx + first.x * radius;
  const fy = cy + first.y * radius;
  ctx.moveTo(fx, fy);
  if (poly) poly.push(fx, fy);

  for (let i = 0; i < m; i += 1) {
    const curr = scratchClipped[i];
    const next = scratchClipped[i + 1 === m ? 0 : i + 1];
    if (curr.limb && next.limb && curr.out && !next.out) {
      const a0 = Math.atan2(curr.y, curr.x);
      let da = Math.atan2(next.y, next.x) - a0;
      while (da > Math.PI) da -= Math.PI * 2;
      while (da < -Math.PI) da += Math.PI * 2;
      const steps = Math.max(2, Math.ceil(Math.abs(da) / 0.14));
      for (let s = 1; s <= steps; s += 1) {
        const ang = a0 + (da * s) / steps;
        const ax = cx + Math.cos(ang) * radius;
        const ay = cy + Math.sin(ang) * radius;
        ctx.lineTo(ax, ay);
        if (poly) poly.push(ax, ay);
      }
    } else {
      const nx = cx + next.x * radius;
      const ny = cy + next.y * radius;
      ctx.lineTo(nx, ny);
      if (poly) poly.push(nx, ny);
    }
  }

  ctx.closePath();
  if (poly && poly.length >= 6) outScreenRings!.push(poly);
  return true;
}

export function GlobeView({
  proxies,
  subscriptions,
  running,
  windowVisible = true,
  runtimeMode = "desktop",
  connections,
  traffic,
  searchQuery,
  testingNodes,
  healthTestProgress,
  onTestAllHealth,
  onSelectProxy,
  onTestSingle,
  onProbeNode,
  onGoSubscriptions,
}: GlobeViewProps) {
  const [showFlow, setShowFlow] = useState<boolean>(true);
  const [selectedGroupName, setSelectedGroupName] = useState<string>("");
  const [selectedRegionCode, setSelectedRegionCode] = useState<string | null>(
    null,
  );
  const [hoveredRegionCode, setHoveredRegionCode] = useState<string | null>(
    null,
  );
  const [statusFilter, setStatusFilter] = useState<StatusFilter>("all");
  const [sortMode, setSortMode] = useState<SortMode>("delay");
  const [sideCollapsed, setSideCollapsed] = useState<boolean>(false);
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
            ? `${g.name} (${splitNodePrefix(g.resolvedNow || g.now || "").label})`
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

  // Aggregate active connections strictly aligned with current scope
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

  // Health summary across current scope
  const healthSummary = useMemo(() => {
    let healthy = 0;
    let unhealthy = 0;
    let untested = 0;
    let fastestDelay: number | null = null;

    for (const node of physicalNodes) {
      const st = getNodeHealthStatus(node);
      if (st === "healthy") {
        healthy += 1;
        if (node.delay && node.delay > 0) {
          if (fastestDelay === null || node.delay < fastestDelay) {
            fastestDelay = node.delay;
          }
        }
      } else if (st === "unhealthy") {
        unhealthy += 1;
      } else {
        untested += 1;
      }
    }
    return {
      total: physicalNodes.length,
      healthy,
      unhealthy,
      untested,
      fastestDelay,
    };
  }, [physicalNodes]);

  // Build region clusters from scoped physical nodes + worldId map for country highlighting
  const { clusters, clusterByWorldId, activeExitName } = useMemo(() => {
    const fallbackSelector =
      candidateGroups.find((g) => g.groupType.toLowerCase() === "selector") ??
      candidateGroups[0] ??
      proxies.groups[0];
    const currentExit = activeGroup
      ? activeGroup.resolvedNow || activeGroup.now || null
      : fallbackSelector?.resolvedNow || fallbackSelector?.now || null;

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
          untestedCount: 0,
          activeConnections: connStat?.count ?? 0,
          activeBytes: connStat?.bytes ?? 0,
          hasSelectedNode: false,
          tier: "untested",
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
      const st = getNodeHealthStatus(node);
      if (st === "healthy" && node.delay && node.delay > 0) {
        cluster.aliveCount += 1;
        if (cluster.bestDelay === null || node.delay < cluster.bestDelay) {
          cluster.bestDelay = node.delay;
          cluster.bestNode = node;
        }
      } else if (st === "unhealthy") {
        cluster.unhealthyCount += 1;
      } else {
        cluster.untestedCount += 1;
      }
    }

    const byWorldId = new Map<string, RegionCluster>();
    const list = Array.from(map.values()).map((c) => {
      c.tier = clusterLatencyTier(c.bestDelay, c.aliveCount, c.unhealthyCount);
      if (!c.bestNode && c.nodes.length > 0) {
        c.bestNode = c.nodes[0];
      }
      c.nodes.sort((a, b) => {
        if (currentExit && a.name === currentExit) return -1;
        if (currentExit && b.name === currentExit) return 1;
        const da =
          a.delay && a.delay > 0 ? a.delay : a.alive === false ? 999999 : 99999;
        const db =
          b.delay && b.delay > 0 ? b.delay : b.alive === false ? 999999 : 99999;
        if (da !== db) return da - db;
        return a.name.localeCompare(b.name);
      });
      if (c.region.worldId) {
        byWorldId.set(c.region.worldId, c);
      }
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
      clusterByWorldId: byWorldId,
      activeExitName: currentExit,
    };
  }, [activeGroup, candidateGroups, physicalNodes, proxies.groups, activeConnStats]);

  // Clear selected or hovered region if it disappeared after group switch
  useEffect(() => {
    if (
      selectedRegionCode &&
      !clusters.some((c) => c.region.code === selectedRegionCode)
    ) {
      setSelectedRegionCode(null);
    }
    if (
      hoveredRegionCode &&
      !clusters.some((c) => c.region.code === hoveredRegionCode)
    ) {
      setHoveredRegionCode(null);
    }
  }, [clusters, selectedRegionCode, hoveredRegionCode]);

  const inspectedCluster = useMemo(() => {
    const code = selectedRegionCode ?? hoveredRegionCode;
    if (!code) return null;
    return clusters.find((c) => c.region.code === code) ?? null;
  }, [clusters, selectedRegionCode, hoveredRegionCode]);

  const selectedCluster = useMemo(
    () =>
      selectedRegionCode
        ? clusters.find((c) => c.region.code === selectedRegionCode) ?? null
        : null,
    [clusters, selectedRegionCode],
  );

  // Base nodes for the right-side list (scoped by selected region + search, BEFORE status filter)
  const scopedListBaseNodes = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    const base = selectedRegionCode
      ? clusters.find((c) => c.region.code === selectedRegionCode)?.nodes ?? []
      : physicalNodes;

    if (!q) return base;
    return base.filter((n) => {
      const geo = detectNodeGeoRegion(n.name);
      const hay = [
        n.name,
        n.nodeType,
        geo?.nameZh || "",
        geo?.nameEn || "",
        geo?.code || "",
      ]
        .join(" ")
        .toLowerCase();
      return hay.includes(q);
    });
  }, [clusters, physicalNodes, selectedRegionCode, searchQuery]);

  // Exact status counts aligned 1:1 with the currently scoped right-side node list
  const listStatusCounts = useMemo(() => {
    let healthy = 0;
    let unhealthy = 0;
    let untested = 0;
    for (const n of scopedListBaseNodes) {
      const st = getNodeHealthStatus(n);
      if (st === "healthy") healthy += 1;
      else if (st === "unhealthy") unhealthy += 1;
      else untested += 1;
    }
    return {
      total: scopedListBaseNodes.length,
      healthy,
      unhealthy,
      untested,
    };
  }, [scopedListBaseNodes]);

  const displayedNodes = useMemo(() => {
    const filtered =
      statusFilter === "all"
        ? scopedListBaseNodes
        : scopedListBaseNodes.filter(
            (n) => getNodeHealthStatus(n) === statusFilter,
          );

    const sorted = [...filtered];
    sorted.sort((a, b) => {
      if (sortMode === "name") return a.name.localeCompare(b.name);
      if (sortMode === "status") {
        const order: Record<NodeHealthStatus, number> = {
          healthy: 0,
          untested: 1,
          unhealthy: 2,
        };
        const sa = order[getNodeHealthStatus(a)];
        const sb = order[getNodeHealthStatus(b)];
        if (sa !== sb) return sa - sb;
      }
      if (activeExitName && a.name === activeExitName) return -1;
      if (activeExitName && b.name === activeExitName) return 1;
      const da =
        a.delay && a.delay > 0 ? a.delay : a.alive === false ? 999999 : 99999;
      const db =
        b.delay && b.delay > 0 ? b.delay : b.alive === false ? 999999 : 99999;
      if (da !== db) return da - db;
      return a.name.localeCompare(b.name);
    });
    return sorted;
  }, [scopedListBaseNodes, statusFilter, sortMode, activeExitName]);

  const isTestingAll = Boolean(healthTestProgress);
  const hasNodes = subscriptions.length > 0 && allPhysicalNodes.length > 0;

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
    downX: 0,
    downY: 0,
    lastX: 0,
    lastY: 0,
    pinchDist: 0,
  });
  const activePointersRef = useRef<Map<number, { x: number; y: number }>>(
    new Map(),
  );

  const renderDataRef = useRef({
    clusters,
    clusterByWorldId,
    showFlow,
    autoRotate,
    selectedRegionCode,
    hoveredRegionCode,
    originLabel: runtimeMode === "openwrt" ? "路由器" : "本机",
    windowVisible,
  });
  renderDataRef.current = {
    clusters,
    clusterByWorldId,
    showFlow,
    autoRotate,
    selectedRegionCode,
    hoveredRegionCode,
    originLabel: runtimeMode === "openwrt" ? "路由器" : "本机",
    windowVisible,
  };

  const projectedBeaconsRef = useRef<ProjectedBeacon[]>([]);
  const projectedLabelsRef = useRef<ProjectedLabelHit[]>([]);
  const projectedCountriesRef = useRef<ProjectedCountryHit[]>([]);
  const loopControlRef = useRef<{ start: () => void; stop: () => void } | null>(
    null,
  );

  useEffect(() => {
    if (windowVisible) {
      loopControlRef.current?.start();
    } else {
      loopControlRef.current?.stop();
    }
  }, [windowVisible]);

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

  // Main Canvas 3D Vector Earth loop — strictly active ONLY while mounted, visible & has nodes
  useEffect(() => {
    if (!hasNodes) return;
    const canvas = canvasRef.current;
    const canvasBox = canvasBoxRef.current;
    if (!canvas || !canvasBox) return;

    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    let themeStyle = readGlobeThemeStyle();
    let themeRgbs = {
      primary: parseColorRgb(themeStyle.primary),
      origin: parseColorRgb(themeStyle.origin),
      download: parseColorRgb(themeStyle.download),
    };

    const refreshTheme = () => {
      themeStyle = readGlobeThemeStyle();
      themeRgbs = {
        primary: parseColorRgb(themeStyle.primary),
        origin: parseColorRgb(themeStyle.origin),
        download: parseColorRgb(themeStyle.download),
      };
    };

    const themeObserver = new MutationObserver(refreshTheme);
    themeObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme", "data-theme-mode", "class", "style"],
    });

    let width = 0;
    let height = 0;
    let dpr = 1;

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

    // True orthographic projection matching the sphere limb (z = 0) pixel-for-pixel
    const projectOrtho = (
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
      return {
        sx: cx + x1 * radius * alt,
        sy: cy + y2 * radius * alt,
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

      // Smooth zoom easing
      const zoomDiff = cam.targetZoom - cam.zoom;
      if (Math.abs(zoomDiff) > 0.0008) {
        cam.zoom += zoomDiff * (1 - Math.exp(-12 * dt));
      } else {
        cam.zoom = cam.targetZoom;
      }

      // Smooth camera focus / inertia / gentle rotation
      if (!cam.dragging) {
        if (cam.targetLon !== null && cam.targetLat !== null) {
          const dLon = shortestLonDelta(cam.rotLon, cam.targetLon);
          const dLat = cam.targetLat - cam.rotLat;
          const ease = 1 - Math.exp(-7.5 * dt);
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
              -60,
              Math.min(60, cam.rotLat + cam.velLat * dt * 60),
            );
            const damp = Math.pow(0.91, dt * 60);
            cam.velLon *= damp;
            cam.velLat *= damp;
          } else if (
            data.autoRotate &&
            !data.hoveredRegionCode &&
            !data.selectedRegionCode
          ) {
            cam.rotLon = normalizeLon(cam.rotLon + 5.2 * dt);
          }
        }
      }

      ctx.save();
      ctx.scale(dpr, dpr);
      ctx.clearRect(0, 0, width, height);

      // Dedicated left stage has no right HUD overlap: center globe & enlarge generously
      const cx = width * 0.5;
      const cy = height * 0.502;
      const baseRadius = Math.min(width * 0.425, height * 0.395);
      const radius = baseRadius * cam.zoom;

      const lonRad = cam.rotLon * DEG2RAD;
      const latRad = cam.rotLat * DEG2RAD;
      const cosLon = Math.cos(lonRad);
      const sinLon = Math.sin(lonRad);
      const cosLat = Math.cos(latRad);
      const sinLat = Math.sin(latRad);

      // View direction in world unit coordinates (for fast per-country bounding-cone culling)
      const viewX = sinLon * cosLat;
      const viewY = -sinLat;
      const viewZ = cosLon * cosLat;

      // 1. Soft studio drop shadow underneath globe + diffused atmospheric outer aura
      ctx.save();
      ctx.translate(cx, cy + radius * 1.035);
      ctx.scale(1, 0.15);
      const shadowGrad = ctx.createRadialGradient(0, 0, 0, 0, 0, radius * 0.88);
      shadowGrad.addColorStop(0, themeStyle.shadowColor);
      shadowGrad.addColorStop(1, "rgba(0,0,0,0)");
      ctx.fillStyle = shadowGrad;
      ctx.beginPath();
      ctx.arc(0, 0, radius * 0.88, 0, Math.PI * 2);
      ctx.fill();
      ctx.restore();

      const haloGrad = ctx.createRadialGradient(
        cx,
        cy,
        radius * 0.88,
        cx,
        cy,
        radius * 1.24,
      );
      haloGrad.addColorStop(0, themeStyle.haloInner);
      haloGrad.addColorStop(1, themeStyle.haloOuter);
      ctx.fillStyle = haloGrad;
      ctx.beginPath();
      ctx.arc(cx, cy, radius * 1.24, 0, Math.PI * 2);
      ctx.fill();

      // 2. Clipped Sphere Surface (Ocean -> Graticule -> Vector Continents -> Highlighted Countries -> 3D Lighting)
      ctx.save();
      ctx.beginPath();
      ctx.arc(cx, cy, radius, 0, Math.PI * 2);
      ctx.clip();

      // 2a. Shaded 3D Ocean Sphere
      const oceanGrad = ctx.createRadialGradient(
        cx - radius * 0.34,
        cy - radius * 0.34,
        radius * 0.08,
        cx,
        cy,
        radius * 1.08,
      );
      oceanGrad.addColorStop(0, themeStyle.oceanHighlight);
      oceanGrad.addColorStop(0.58, themeStyle.oceanMid);
      oceanGrad.addColorStop(1, themeStyle.oceanEdge);
      ctx.fillStyle = oceanGrad;
      ctx.fillRect(cx - radius - 2, cy - radius - 2, radius * 2 + 4, radius * 2 + 4);

      // 2b. Subtle Spherical Lat/Lon Graticule
      ctx.lineWidth = 0.7;
      for (let g = 0; g < GRATICULE_CURVES.length; g += 1) {
        const curve = GRATICULE_CURVES[g];
        const pts = curve.pts;
        ctx.strokeStyle = curve.isEquator
          ? themeStyle.equator
          : themeStyle.graticule;
        if (curve.isEquator) {
          ctx.setLineDash([4, 4]);
        } else {
          ctx.setLineDash([]);
        }
        ctx.beginPath();
        let started = false;
        for (let i = 0; i < pts.length; i += 3) {
          const p = projectOrtho(
            pts[i],
            pts[i + 1],
            pts[i + 2],
            cosLon,
            sinLon,
            cosLat,
            sinLat,
            cx,
            cy,
            radius,
          );
          if (p.z > 0.01) {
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
      ctx.setLineDash([]);

      // 2c. Base 3D Vector Continents & Country Borders (single batched fill + crisp hairline stroke)
      const activeCountriesToHighlight: Array<{
        country: PrecomputedCountry;
        cluster: RegionCluster;
        emphasized: boolean;
      }> = [];

      ctx.beginPath();
      for (let i = 0; i < PRECOMPUTED_COUNTRIES.length; i += 1) {
        const country = PRECOMPUTED_COUNTRIES[i];
        const dot =
          country.cx * viewX + country.cy * viewY + country.cz * viewZ;
        if (dot < -country.sinBound) continue;

        let drawn = false;
        for (let r = 0; r < country.rings.length; r += 1) {
          if (
            traceSphericalRing(
              ctx,
              country.rings[r],
              cosLon,
              sinLon,
              cosLat,
              sinLat,
              cx,
              cy,
              radius,
            )
          ) {
            drawn = true;
          }
        }

        if (drawn) {
          const cluster = data.clusterByWorldId.get(country.id);
          if (cluster) {
            const emphasized =
              cluster.region.code === data.selectedRegionCode ||
              cluster.region.code === data.hoveredRegionCode;
            activeCountriesToHighlight.push({ country, cluster, emphasized });
          }
        }
      }

      ctx.fillStyle = themeStyle.landFill;
      ctx.fill();
      ctx.strokeStyle = themeStyle.landStroke;
      ctx.lineWidth = themeStyle.isDark ? 0.65 : 0.72;
      ctx.lineJoin = "round";
      ctx.stroke();

      // 2d. Highlight Active-Node Countries directly on their 3D Country Silhouettes + collect hit polygons
      const countryHits: ProjectedCountryHit[] = [];
      for (const entry of activeCountriesToHighlight) {
        const { country, cluster, emphasized } = entry;
        const tRgb = parseColorRgb(tierColor(cluster.tier));
        const screenRings: number[][] = [];
        ctx.beginPath();
        for (let r = 0; r < country.rings.length; r += 1) {
          traceSphericalRing(
            ctx,
            country.rings[r],
            cosLon,
            sinLon,
            cosLat,
            sinLat,
            cx,
            cy,
            radius,
            screenRings,
          );
        }
        if (screenRings.length > 0) {
          let minX = Infinity;
          let minY = Infinity;
          let maxX = -Infinity;
          let maxY = -Infinity;
          for (const poly of screenRings) {
            for (let k = 0; k < poly.length; k += 2) {
              const px = poly[k];
              const py = poly[k + 1];
              if (px < minX) minX = px;
              if (px > maxX) maxX = px;
              if (py < minY) minY = py;
              if (py > maxY) maxY = py;
            }
          }
          countryHits.push({
            code: cluster.region.code,
            minX,
            minY,
            maxX,
            maxY,
            rings: screenRings,
          });
        }
        const fillAlpha = emphasized
          ? themeStyle.isDark
            ? 0.42
            : 0.34
          : themeStyle.isDark
            ? 0.22
            : 0.2;
        const strokeAlpha = emphasized ? 0.92 : themeStyle.isDark ? 0.62 : 0.52;
        ctx.fillStyle = rgba(tRgb, fillAlpha);
        ctx.fill();
        ctx.strokeStyle = rgba(tRgb, strokeAlpha);
        ctx.lineWidth = emphasized ? 1.45 : 0.9;
        ctx.stroke();
      }

      // 2e. 3D Spherical Specular Gleam + Lower-Right Terminator Shading + Fresnel Limb Glow
      const specGrad = ctx.createRadialGradient(
        cx - radius * 0.38,
        cy - radius * 0.38,
        radius * 0.02,
        cx - radius * 0.2,
        cy - radius * 0.2,
        radius * 0.95,
      );
      specGrad.addColorStop(0, themeStyle.specularColor);
      specGrad.addColorStop(0.55, "rgba(255,255,255,0)");
      ctx.fillStyle = specGrad;
      ctx.fillRect(cx - radius, cy - radius, radius * 2, radius * 2);

      const termGrad = ctx.createRadialGradient(
        cx - radius * 0.3,
        cy - radius * 0.3,
        radius * 0.52,
        cx,
        cy,
        radius * 1.04,
      );
      termGrad.addColorStop(0, "rgba(0,0,0,0)");
      termGrad.addColorStop(0.7, "rgba(0,0,0,0)");
      termGrad.addColorStop(1, themeStyle.terminatorColor);
      ctx.fillStyle = termGrad;
      ctx.fillRect(cx - radius, cy - radius, radius * 2, radius * 2);

      const fresnelGrad = ctx.createRadialGradient(
        cx,
        cy,
        radius * (themeStyle.isDark ? 0.86 : 0.92),
        cx,
        cy,
        radius,
      );
      fresnelGrad.addColorStop(0, "rgba(0,0,0,0)");
      fresnelGrad.addColorStop(1, themeStyle.rimGlow);
      ctx.fillStyle = fresnelGrad;
      ctx.fillRect(cx - radius, cy - radius, radius * 2, radius * 2);

      ctx.restore(); // End sphere surface clip

      // Crisp thin outer sphere rim ring
      ctx.strokeStyle = themeStyle.rimStroke;
      ctx.lineWidth = 1.1;
      ctx.beginPath();
      ctx.arc(cx, cy, radius, 0, Math.PI * 2);
      ctx.stroke();

      // 3. Elevated 3D Great-Circle SLERP Arcs & Luminous Pulses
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

        const shouldDrawArc = data.showFlow
          ? isFlowActive ||
            isHighlighted ||
            (!hasAnyFlow && cluster.hasSelectedNode)
          : isHighlighted;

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
        const arcPeak = 0.08 + Math.min(0.28, (angDist / Math.PI) * 0.34);

        const arcRgb =
          data.showFlow && isFlowActive
            ? themeRgbs.download
            : parseColorRgb(tierColor(cluster.tier));

        const intensity = isFlowActive
          ? 0.55 + 0.45 * (cluster.activeConnections / maxFlowCount)
          : isHighlighted || cluster.hasSelectedNode
            ? 0.92
            : 0.38;

        const segments = 32;
        const traceArc = () => {
          ctx.beginPath();
          let started = false;
          for (let s = 0; s <= segments; s += 1) {
            const t = s / segments;
            const pt = slerpUnit(ORIGIN_UNIT, destUnit, t);
            const alt = 1 + Math.sin(t * Math.PI) * arcPeak;
            const p = projectOrtho(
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
            // Arc point is visible if in front of sphere OR soaring outside sphere radius
            const distFromCenter = Math.hypot(p.sx - cx, p.sy - cy);
            if (p.z > -0.02 || distFromCenter > radius * 0.99) {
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
        };

        // Soft outer bloom stroke
        if (isHighlighted || isFlowActive || cluster.hasSelectedNode) {
          traceArc();
          ctx.strokeStyle = rgba(
            arcRgb,
            (isHighlighted ? 0.24 : 0.14) * (themeStyle.isDark ? 1.15 : 0.9),
          );
          ctx.lineWidth = isHighlighted ? 5.2 : 4.0;
          ctx.lineCap = "round";
          ctx.stroke();
        }

        // Crisp core arc stroke
        traceArc();
        ctx.strokeStyle = rgba(
          arcRgb,
          (isHighlighted ? 0.94 : intensity * 0.78) *
            (themeStyle.isDark ? 1 : 0.88),
        );
        ctx.lineWidth = isHighlighted
          ? 2.0
          : isFlowActive
            ? 1.45 + (cluster.activeConnections / maxFlowCount) * 1.1
            : 1.15;
        ctx.lineCap = "round";
        ctx.stroke();

        // Traveling luminous pulse comet (active when 实时流向 is checked)
        const animateParticles =
          data.showFlow &&
          (isFlowActive || isHighlighted || cluster.hasSelectedNode);
        if (animateParticles) {
          const particleCount = isFlowActive
            ? Math.min(3, 1 + Math.floor(cluster.activeConnections / 4))
            : 1;
          const speed = isFlowActive
            ? 0.4 + (cluster.activeConnections / maxFlowCount) * 0.22
            : 0.3;
          const phaseOffset =
            (cluster.region.code.charCodeAt(0) * 0.17 +
              cluster.region.code.charCodeAt(1) * 0.29) %
            1;

          for (let k = 0; k < particleCount; k += 1) {
            const tHead =
              (elapsed * speed + phaseOffset + k / particleCount) % 1;
            const ptHead = slerpUnit(ORIGIN_UNIT, destUnit, tHead);
            const altHead = 1 + Math.sin(tHead * Math.PI) * arcPeak;
            const pHead = projectOrtho(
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
            const distHead = Math.hypot(pHead.sx - cx, pHead.sy - cy);
            if (pHead.z <= -0.02 && distHead <= radius * 0.99) continue;

            const tTail = Math.max(0, tHead - 0.085);
            const ptTail = slerpUnit(ORIGIN_UNIT, destUnit, tTail);
            const altTail = 1 + Math.sin(tTail * Math.PI) * arcPeak;
            const pTail = projectOrtho(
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
            tailGrad.addColorStop(1, rgba(arcRgb, 0.96));
            ctx.strokeStyle = tailGrad;
            ctx.lineWidth = 2.6;
            ctx.beginPath();
            ctx.moveTo(pTail.sx, pTail.sy);
            ctx.lineTo(pHead.sx, pHead.sy);
            ctx.stroke();

            ctx.fillStyle = rgba(arcRgb, 0.35);
            ctx.beginPath();
            ctx.arc(pHead.sx, pHead.sy, 5.2, 0, Math.PI * 2);
            ctx.fill();

            ctx.fillStyle = "#ffffff";
            ctx.beginPath();
            ctx.arc(pHead.sx, pHead.sy, 2.2, 0, Math.PI * 2);
            ctx.fill();
          }
        }
      }

      // 4. Origin Anchor (本机 / 路由器)
      const pOrigin = projectOrtho(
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
      if (pOrigin.z > 0.02) {
        const pulse = (elapsed * 0.85) % 1;
        ctx.strokeStyle = rgba(themeRgbs.origin, (1 - pulse) * 0.55);
        ctx.lineWidth = 1.3;
        ctx.beginPath();
        ctx.arc(pOrigin.sx, pOrigin.sy, 5 + pulse * 13, 0, Math.PI * 2);
        ctx.stroke();

        ctx.fillStyle = themeStyle.pinHalo;
        ctx.beginPath();
        ctx.arc(pOrigin.sx, pOrigin.sy, 5.2, 0, Math.PI * 2);
        ctx.fill();

        ctx.fillStyle = themeStyle.origin;
        ctx.beginPath();
        ctx.arc(pOrigin.sx, pOrigin.sy, 3.8, 0, Math.PI * 2);
        ctx.fill();

        ctx.fillStyle = "#ffffff";
        ctx.beginPath();
        ctx.arc(pOrigin.sx, pOrigin.sy, 1.5, 0, Math.PI * 2);
        ctx.fill();
      }

      // 5. Precision Region Radar Beacons (sorted back-to-front by Z)
      const projectedList: Array<{
        cluster: RegionCluster;
        sx: number;
        sy: number;
        z: number;
      }> = [];
      for (const cluster of data.clusters) {
        const p = projectOrtho(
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
        if (p.z > 0.02) {
          projectedList.push({ cluster, sx: p.sx, sy: p.sy, z: p.z });
        }
      }
      projectedList.sort((a, b) => a.z - b.z);

      const hitList: ProjectedBeacon[] = [];
      const hudSafeRight = width - 12;
      const labelCandidates: Array<{
        cluster: RegionCluster;
        sx: number;
        sy: number;
        z: number;
        basePinR: number;
        pinRgb: [number, number, number];
        isSelected: boolean;
        isHovered: boolean;
      }> = [];

      // Pass 5a: Draw all region pins first so labels never get covered by closer pins
      for (const item of projectedList) {
        const { cluster, sx, sy, z } = item;
        const isSelected = cluster.region.code === data.selectedRegionCode;
        const isHovered = cluster.region.code === data.hoveredRegionCode;
        const pinRgb = parseColorRgb(tierColor(cluster.tier));

        const basePinR =
          isSelected || isHovered
            ? 5.6
            : cluster.hasSelectedNode || cluster.activeConnections > 0
              ? 4.6
              : 3.7;
        const depthAlpha = Math.min(1, 0.45 + z * 0.65);

        if (isSelected || isHovered || cluster.hasSelectedNode) {
          const ringPulse = (elapsed * 1.05) % 1;
          ctx.strokeStyle = rgba(pinRgb, (1 - ringPulse) * 0.6 * depthAlpha);
          ctx.lineWidth = 1.4;
          ctx.beginPath();
          ctx.arc(sx, sy, basePinR + ringPulse * 11, 0, Math.PI * 2);
          ctx.stroke();
        }

        ctx.fillStyle = rgba(pinRgb, 0.24 * depthAlpha);
        ctx.beginPath();
        ctx.arc(sx, sy, basePinR + 3.4, 0, Math.PI * 2);
        ctx.fill();

        ctx.fillStyle = themeStyle.pinHalo;
        ctx.beginPath();
        ctx.arc(sx, sy, basePinR + 1.2, 0, Math.PI * 2);
        ctx.fill();

        ctx.fillStyle = rgba(pinRgb, depthAlpha);
        ctx.beginPath();
        ctx.arc(sx, sy, basePinR, 0, Math.PI * 2);
        ctx.fill();

        ctx.fillStyle = rgba([255, 255, 255], 0.92 * depthAlpha);
        ctx.beginPath();
        ctx.arc(sx, sy, basePinR * 0.34, 0, Math.PI * 2);
        ctx.fill();

        hitList.push({
          code: cluster.region.code,
          sx,
          sy,
          z,
          radius: Math.max(15, basePinR + 11),
        });

        if (z > 0.28 && sx >= 4 && sx <= width - 4 && sy >= 4 && sy <= height - 4) {
          labelCandidates.push({
            cluster,
            sx,
            sy,
            z,
            basePinR,
            pinRgb,
            isSelected,
            isHovered,
          });
        }
      }

      // Pass 5b: Draw non-overlapping frosted callout pills cleanly on top of all pins
      const drawnBoxes: Array<{ x1: number; y1: number; x2: number; y2: number }> = [];
      const intersectsBox = (x1: number, y1: number, x2: number, y2: number) =>
        drawnBoxes.some(
          (b) => !(x2 + 4 < b.x1 || x1 - 4 > b.x2 || y2 + 3 < b.y1 || y1 - 3 > b.y2),
        );

      // Draw origin label first and reserve its box
      if (pOrigin.z > 0.3) {
        const label = data.originLabel;
        ctx.font = "600 10.5px system-ui, -apple-system, sans-serif";
        const tw = ctx.measureText(label).width;
        const boxW = tw + 14;
        const boxH = 19;
        const bx = pOrigin.sx - boxW / 2;
        const by = pOrigin.sy + 9;
        ctx.fillStyle = themeStyle.labelBg;
        drawRoundedRect(ctx, bx, by, boxW, boxH, 999);
        ctx.fill();
        ctx.strokeStyle = rgba(themeRgbs.origin, 0.42);
        ctx.lineWidth = 0.9;
        ctx.stroke();
        ctx.fillStyle = themeStyle.origin;
        ctx.textBaseline = "middle";
        ctx.fillText(label, bx + 7, by + boxH / 2 + 0.5);
        drawnBoxes.push({ x1: bx, y1: by, x2: bx + boxW, y2: by + boxH });
      }

      // Prioritize selected / hovered / active regions when placing labels
      labelCandidates.sort((a, b) => {
        const pa =
          (a.isSelected ? 100 : 0) +
          (a.isHovered ? 80 : 0) +
          (a.cluster.hasSelectedNode ? 40 : 0) +
          (a.cluster.activeConnections > 0 ? 20 : 0) +
          a.z * 10;
        const pb =
          (b.isSelected ? 100 : 0) +
          (b.isHovered ? 80 : 0) +
          (b.cluster.hasSelectedNode ? 40 : 0) +
          (b.cluster.activeConnections > 0 ? 20 : 0) +
          b.z * 10;
        return pb - pa;
      });

      let placedRegionLabels = 0;
      const labelHits: ProjectedLabelHit[] = [];
      for (const cand of labelCandidates) {
        const { cluster, sx, sy, basePinR, pinRgb, isSelected, isHovered } = cand;
        const forceShow = isSelected || isHovered;
        if (!forceShow && placedRegionLabels >= 8) continue;

        const shortName = cluster.region.nameZh.replace(/^中国/, "");
        const text = `${shortName} ${cluster.nodes.length}`;
        ctx.font = forceShow
          ? "600 11px system-ui, -apple-system, sans-serif"
          : "500 10.5px system-ui, -apple-system, sans-serif";
        const tw = ctx.measureText(text).width;
        const padX = 7;
        const boxW = tw + padX * 2;
        const boxH = 20;

        // Try right side first (unless near HUD), then left side, then above
        const rightBx = sx + basePinR + 8;
        const leftBx = sx - basePinR - 8 - boxW;
        const tryPositions: Array<[number, number]> =
          rightBx + boxW > hudSafeRight
            ? [
                [Math.max(8, leftBx), sy - boxH / 2],
                [sx - boxW / 2, sy - basePinR - boxH - 5],
              ]
            : [
                [rightBx, sy - boxH / 2],
                [Math.max(8, leftBx), sy - boxH / 2],
                [sx - boxW / 2, sy - basePinR - boxH - 5],
              ];

        let chosen: [number, number] | null = null;
        for (const [tx, ty] of tryPositions) {
          if (tx < 6 || tx + boxW > hudSafeRight || ty < 52 || ty + boxH > height - 44) {
            continue;
          }
          if (!intersectsBox(tx, ty, tx + boxW, ty + boxH)) {
            chosen = [tx, ty];
            break;
          }
        }
        if (!chosen && forceShow) {
          chosen = [
            Math.max(8, Math.min(hudSafeRight - boxW, tryPositions[0][0])),
            Math.max(54, Math.min(height - 46 - boxH, tryPositions[0][1])),
          ];
        }
        if (!chosen) continue;

        const [bx, by] = chosen;
        ctx.fillStyle = themeStyle.labelBg;
        drawRoundedRect(ctx, bx, by, boxW, boxH, 999);
        ctx.fill();

        ctx.strokeStyle = forceShow
          ? rgba(pinRgb, 0.82)
          : themeStyle.labelBorder;
        ctx.lineWidth = forceShow ? 1.15 : 0.8;
        ctx.stroke();

        ctx.fillStyle = themeStyle.labelFg;
        ctx.textBaseline = "middle";
        ctx.fillText(text, bx + padX, by + boxH / 2 + 0.5);
        drawnBoxes.push({ x1: bx, y1: by, x2: bx + boxW, y2: by + boxH });
        labelHits.push({
          code: cluster.region.code,
          x1: bx - 3,
          y1: by - 3,
          x2: bx + boxW + 3,
          y2: by + boxH + 3,
        });
        placedRegionLabels += 1;
      }

      projectedBeaconsRef.current = hitList;
      projectedLabelsRef.current = labelHits;
      projectedCountriesRef.current = countryHits;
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

    const handleWheel = (e: WheelEvent) => {
      const isPinch = e.ctrlKey || e.metaKey;
      if (!isPinch && Math.abs(e.deltaX) > Math.abs(e.deltaY)) return;

      const deltaPx =
        e.deltaMode === 1
          ? e.deltaY * 28
          : e.deltaMode === 2
            ? e.deltaY * 320
            : e.deltaY;
      const factor = isPinch ? 0.0085 : 0.0016;
      const rawStep = -deltaPx * factor;
      const clampedStep = Math.max(-0.22, Math.min(0.22, rawStep));
      const cur = camRef.current.targetZoom;
      const next = Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, cur + clampedStep));

      if (!isPinch && Math.abs(next - cur) < 0.0005) {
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
  }, [hasNodes]);

  // Pointer hit-testing: supports clicking/hovering Pill Text Labels, Radar Pins, AND Highlighted Country Landmasses
  const findRegionAt = (clientX: number, clientY: number): string | null => {
    const canvas = canvasRef.current;
    if (!canvas) return null;
    const rect = canvas.getBoundingClientRect();
    const x = clientX - rect.left;
    const y = clientY - rect.top;

    // 1. Pill text labels (highest precision, top-most first)
    const labels = projectedLabelsRef.current;
    for (let i = labels.length - 1; i >= 0; i -= 1) {
      const lb = labels[i];
      if (x >= lb.x1 && x <= lb.x2 && y >= lb.y1 && y <= lb.y2) {
        return lb.code;
      }
    }

    // 2. Radar pin beacons (front-most Z first)
    const beacons = projectedBeaconsRef.current;
    for (let i = beacons.length - 1; i >= 0; i -= 1) {
      const b = beacons[i];
      const dx = x - b.sx;
      const dy = y - b.sy;
      if (dx * dx + dy * dy <= b.radius * b.radius) {
        return b.code;
      }
    }

    // 3. Highlighted country silhouettes (AABB + ray-cast point-in-polygon)
    const countries = projectedCountriesRef.current;
    for (let i = countries.length - 1; i >= 0; i -= 1) {
      const c = countries[i];
      if (x < c.minX || x > c.maxX || y < c.minY || y > c.maxY) continue;
      for (let r = 0; r < c.rings.length; r += 1) {
        if (pointInRing(x, y, c.rings[r])) {
          return c.code;
        }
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
    cam.downX = e.clientX;
    cam.downY = e.clientY;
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
      if (Math.hypot(e.clientX - cam.downX, e.clientY - cam.downY) > 5) {
        cam.dragMoved = true;
      }
      const sensitivity = 0.34 / cam.zoom;
      const dLon = -dx * sensitivity;
      const dLat = dy * sensitivity;
      cam.rotLon = normalizeLon(cam.rotLon + dLon);
      cam.rotLat = Math.max(-60, Math.min(60, cam.rotLat + dLat));
      cam.velLon = dLon * 0.65;
      cam.velLat = dLat * 0.65;
      cam.lastX = e.clientX;
      cam.lastY = e.clientY;
      return;
    }

    const hit = findRegionAt(e.clientX, e.clientY);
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

    if (wasClick && e.type !== "pointercancel") {
      const hit = findRegionAt(e.clientX, e.clientY);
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

  if (!hasNodes) {
    return (
      <section className="card empty-state-box">
        <span className="empty-state-icon">
          <Globe2 size={22} />
        </span>
        <div style={{ fontWeight: 600, fontSize: 15, color: "var(--text)" }}>
          暂无可展示的全球节点
        </div>
        <div style={{ fontSize: 13 }}>
          导入并启用远程订阅或本地 YAML 配置后，即可在 3D 全球节点雷达中实时查看各国节点分布、健康延迟与流量流向。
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
    );
  }

  return (
    <div className={`globe-cockpit ${sideCollapsed ? "side-collapsed" : ""}`}>
      {/* Left: Enlarged 3D Vector Earth Stage */}
      <section className="card globe-stage-card" aria-label="全球节点雷达">
        {/* Top Floating Overlay Bar */}
        <div className="globe-top-bar">
          <div className="globe-top-left">
            {groupOptions.length > 0 && (
              <div className="globe-group-select">
                <SelectMenu
                  value={effectiveGroupKey}
                  options={groupOptions}
                  onChange={(val) => {
                    setSelectedGroupName(val);
                    setSelectedRegionCode(null);
                  }}
                  ariaLabel="选择策略组范围"
                  compact
                />
              </div>
            )}

            <button
              type="button"
              role="checkbox"
              aria-checked={showFlow}
              className={`globe-flow-toggle ${showFlow ? "checked" : ""}`}
              onClick={() => setShowFlow((v) => !v)}
              title="显示实时代理流量大圆飞线与流向光粒"
            >
              <span className="globe-flow-checkbox" aria-hidden="true">
                {showFlow && <Check size={10.5} strokeWidth={3} />}
              </span>
              <span>实时流向</span>
            </button>

            <button
              type="button"
              className="globe-test-btn"
              disabled={!running || physicalNodes.length === 0 || isTestingAll}
              onClick={() =>
                onTestAllHealth(
                  selectedCluster
                    ? selectedCluster.nodes.map((n) => n.name)
                    : activeGroup
                      ? physicalNodes.map((n) => n.name)
                      : undefined,
                )
              }
              title={
                selectedCluster
                  ? `检测 ${selectedCluster.region.nameZh} 的 ${selectedCluster.nodes.length} 个节点`
                  : "一键检测当前范围全部节点延迟"
              }
            >
              {isTestingAll ? (
                <>
                  <Loader2 size={13} className="is-spinning" />
                  <span className="mono">
                    {healthTestProgress!.done}/{healthTestProgress!.total}
                  </span>
                </>
              ) : (
                <>
                  <Activity size={13} />
                  <span>
                    {selectedCluster
                      ? `测速 ${selectedCluster.region.nameZh.replace(/^中国/, "")}`
                      : "一键测速"}
                  </span>
                </>
              )}
            </button>
          </div>

          <div className="globe-top-right">
            <div className="globe-controls">
              <button
                type="button"
                className="globe-icon-btn"
                title={autoRotate ? "暂停自转" : "开启自转"}
                aria-label={autoRotate ? "暂停自转" : "开启自转"}
                onClick={() => setAutoRotate((v) => !v)}
              >
                {autoRotate ? <Pause size={14} /> : <Play size={14} />}
              </button>
              <button
                type="button"
                className="globe-icon-btn"
                title="放大"
                aria-label="放大"
                onClick={() => handleZoomStep(0.18)}
              >
                <ZoomIn size={14} />
              </button>
              <button
                type="button"
                className="globe-icon-btn"
                title="缩小"
                aria-label="缩小"
                onClick={() => handleZoomStep(-0.18)}
              >
                <ZoomOut size={14} />
              </button>
              <button
                type="button"
                className="globe-icon-btn"
                title="重置视角"
                aria-label="重置视角"
                onClick={handleResetView}
              >
                <RotateCcw size={14} />
              </button>
            </div>
          </div>
        </div>

        {/* Full-Stage Interactive 3D Vector Earth */}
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

          {/* Bottom Single-Row Region Focus Strip */}
          {clusters.length > 0 && (
            <div className="globe-bottom-bar">
              <div className="globe-region-chips" aria-label="快捷区域聚焦">
                {clusters.slice(0, 12).map((c) => {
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
                      <span
                        className="globe-chip-dot"
                        style={{ background: tierColor(c.tier) }}
                      />
                      <span>{c.region.flag}</span>
                      <span>{c.region.nameZh.replace(/^中国/, "")}</span>
                      <span className="mono" style={{ opacity: 0.72 }}>
                        {c.nodes.length}
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>
          )}
          {/* Docked Right-Edge Expand Arrow when Right Panel is Minimized */}
          {sideCollapsed && (
            <button
              type="button"
              className="globe-expand-handle"
              onClick={() => setSideCollapsed(false)}
              title="展开右侧节点面板"
              aria-label="展开右侧节点面板"
            >
              <ChevronLeft size={15} />
              <span className="globe-expand-count mono">
                {selectedCluster
                  ? `${selectedCluster.region.flag}${selectedCluster.nodes.length}`
                  : listStatusCounts.total}
              </span>
            </button>
          )}
        </div>
      </section>

      {/* Right: Collapsible Integrated Telemetry + Scrollable Node List Panel */}
      {!sideCollapsed && (
      <aside className="card globe-side-card" aria-label="全球节点态势与列表">
        {/* Top Compact Telemetry Summary */}
        <div className="globe-side-summary">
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
                <div className="globe-hud-head-actions">
                  {selectedRegionCode && (
                    <button
                      type="button"
                      className="globe-hud-clear"
                      onClick={() => setSelectedRegionCode(null)}
                    >
                      全球
                    </button>
                  )}
                  <button
                    type="button"
                    className="globe-side-collapse-btn"
                    onClick={() => setSideCollapsed(true)}
                    title="收起右侧面板"
                    aria-label="收起右侧面板"
                  >
                    <ChevronRight size={15} />
                  </button>
                </div>
              </div>

              <div className="globe-side-metrics">
                <div className="globe-hud-stat">
                  <span className="globe-hud-label">可用 / 总数</span>
                  <span className="globe-hud-val mono">
                    {inspectedCluster.aliveCount}/{inspectedCluster.nodes.length}
                  </span>
                </div>
                <div className="globe-hud-stat">
                  <span className="globe-hud-label">最优延迟</span>
                  <span
                    className="globe-hud-val mono"
                    style={{ color: tierColor(inspectedCluster.tier) }}
                  >
                    {inspectedCluster.bestDelay
                      ? `${inspectedCluster.bestDelay} ms`
                      : inspectedCluster.unhealthyCount > 0
                        ? "超时"
                        : "未测"}
                  </span>
                </div>
                <div className="globe-hud-stat">
                  <span className="globe-hud-label">连接 / 流量</span>
                  <span
                    className="globe-hud-val mono"
                    title={`累计流量 ${formatBytes(inspectedCluster.activeBytes)}`}
                  >
                    {inspectedCluster.activeConnections}
                  </span>
                </div>
              </div>

              {canSelectInGroup && activeGroup && inspectedCluster.bestNode && (
                <button
                  type="button"
                  className="btn btn-primary btn-sm globe-hud-action"
                  title={`切换最优：${splitNodePrefix(inspectedCluster.bestNode.name).label}`}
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
                  <Activity size={14} style={{ color: "var(--primary)", flexShrink: 0 }} />
                  <span>节点态势</span>
                  <span className="badge badge-neutral mono">
                    {clusters.length} 地区
                  </span>
                </div>
                <div className="globe-hud-head-actions">
                  {running && traffic && (
                    <div className="globe-live-inline mono" title="当前全局实时速率">
                      <span className="globe-live-dot" />
                      <span>↓ {formatRate(traffic.down, true)}</span>
                    </div>
                  )}
                  <button
                    type="button"
                    className="globe-side-collapse-btn"
                    onClick={() => setSideCollapsed(true)}
                    title="收起右侧面板"
                    aria-label="收起右侧面板"
                  >
                    <ChevronRight size={15} />
                  </button>
                </div>
              </div>

              <div className="globe-side-metrics">
                <div className="globe-hud-stat">
                  <span className="globe-hud-label">可用 / 总数</span>
                  <span className="globe-hud-val mono">
                    {healthSummary.healthy}/{healthSummary.total}
                  </span>
                </div>
                <div className="globe-hud-stat">
                  <span className="globe-hud-label">最快延迟</span>
                  <span
                    className="globe-hud-val mono"
                    style={{
                      color:
                        healthSummary.fastestDelay !== null
                          ? tierColor(
                              clusterLatencyTier(
                                healthSummary.fastestDelay,
                                healthSummary.healthy,
                                healthSummary.unhealthy,
                              ),
                            )
                          : undefined,
                    }}
                  >
                    {healthSummary.fastestDelay !== null
                      ? `${healthSummary.fastestDelay} ms`
                      : "待测"}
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
                    {splitNodePrefix(activeExitName).label}
                  </span>
                </div>
              )}

              <div className="globe-hud-legend">
                <span>
                  <i style={{ background: "#10b981" }} />
                  ≤120ms
                </span>
                <span>
                  <i style={{ background: "#3b82f6" }} />
                  ≤300ms
                </span>
                <span>
                  <i style={{ background: "#f59e0b" }} />
                  ≤600ms
                </span>
                <span>
                  <i style={{ background: "#ef4444" }} />
                  超时
                </span>
              </div>
            </>
          )}
        </div>

        {/* Compact Filter + Sort Toolbar */}
        <div className="globe-side-toolbar">
          <div className="globe-side-toolbar-top">
            <div className="globe-side-list-title">
              <span>
                {selectedCluster
                  ? `${selectedCluster.region.nameZh.replace(/^中国/, "")} 节点`
                  : "节点列表"}
              </span>
              <span className="badge badge-neutral mono">
                {displayedNodes.length}
              </span>
              {activeGroup && !canSelectInGroup && (
                <span className="badge badge-neutral">
                  {activeGroup.groupType}
                </span>
              )}
            </div>
            <div style={{ width: 108 }}>
              <SelectMenu
                compact
                ariaLabel="节点排序方式"
                value={sortMode}
                onChange={(v) => setSortMode(v as SortMode)}
                options={[
                  { value: "delay", label: "延迟优先" },
                  { value: "status", label: "可用优先" },
                  { value: "name", label: "按名称" },
                ]}
              />
            </div>
          </div>

          <div
            className="globe-side-filters"
            role="tablist"
            aria-label="健康状态筛选"
          >
            {(
              [
                ["all", `全部 ${listStatusCounts.total}`],
                ["healthy", `可用 ${listStatusCounts.healthy}`],
                ["unhealthy", `超时 ${listStatusCounts.unhealthy}`],
                ["untested", `待测 ${listStatusCounts.untested}`],
              ] as const
            ).map(([val, label]) => (
              <button
                key={val}
                type="button"
                role="tab"
                aria-selected={statusFilter === val}
                className={`globe-filter-pill ${statusFilter === val ? "active" : ""}`}
                onClick={() => setStatusFilter(val)}
              >
                {label}
              </button>
            ))}
          </div>
        </div>

        {/* Independently Scrollable Compact Node List */}
        <div className="globe-side-list">
          {displayedNodes.length === 0 ? (
            <div className="globe-nodes-empty">
              {physicalNodes.length === 0
                ? "当前策略组暂无可识别的物理节点。"
                : "没有匹配当前筛选条件的节点。"}
            </div>
          ) : (
            displayedNodes.map((node) => {
              const isSelected = activeExitName === node.name;
              const isTesting = testingNodes.has(node.name);
              const connInfo = activeConnStats.byNode.get(node.name);
              const { label } = splitNodePrefix(node.name);
              const geoFlag = detectNodeGeoRegion(node.name)?.flag;
              const isAlive = node.alive !== false;
              const clickable =
                canSelectInGroup && Boolean(activeGroup) && running;

              return (
                <div
                  key={node.name}
                  className={`globe-node-row ${isSelected ? "selected" : ""} ${clickable ? "clickable" : ""}`}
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
                          if (e.target !== e.currentTarget) return;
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
                      {geoFlag && !hasFlagEmoji(label) && (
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
                        aria-label={`测速 ${label}`}
                        disabled={!running || isTesting}
                        onClick={(e) => {
                          e.stopPropagation();
                          onTestSingle(node.name);
                        }}
                      >
                        <Zap size={11.5} />
                      </button>
                      {onProbeNode && (
                        <button
                          type="button"
                          className="globe-mini-btn"
                          title="探测出口与解锁"
                          aria-label={`探测 ${label} 出口与解锁`}
                          disabled={!running}
                          onClick={(e) => {
                            e.stopPropagation();
                            onProbeNode(node.name);
                          }}
                        >
                          <ShieldCheck size={11.5} />
                        </button>
                      )}
                    </div>
                  </div>
                </div>
              );
            })
          )}
        </div>
      </aside>
      )}
    </div>
  );
}
