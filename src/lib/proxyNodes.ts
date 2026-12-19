import { stripNodeSubPrefix } from "./geoNodes";
import type { CustomProxyGroup, ProxiesOverview, ProxyNodeItem } from "../types";

export function resolvePrimaryProxyTarget(groups: CustomProxyGroup[]): string {
  const primary =
    groups.find((g) => g.id === "grp-proxy" || g.name === "Proxy 节点选择") ??
    groups.find(
      (g) =>
        g.id !== "grp-reject" &&
        g.name !== "广告拦截" &&
        g.id !== "grp-final" &&
        g.name !== "Final 兜底"
    ) ??
    groups.find((g) => g.id !== "grp-reject" && g.name !== "广告拦截");
  return primary?.name || "Proxy 节点选择";
}

export function resolveFallbackTarget(groups: CustomProxyGroup[]): string {
  const finalGrp = groups.find(
    (g) => g.id === "grp-final" || g.name === "Final 兜底"
  );
  return finalGrp?.name || resolvePrimaryProxyTarget(groups);
}

export const META_NODE_TYPES = new Set([
  "selector",
  "urltest",
  "fallback",
  "loadbalance",
  "relay",
  "direct",
  "reject",
  "rejectdrop",
  "pass",
  "passrule",
  "compatible",
]);

const BUILTIN_NON_TESTABLE_TYPES = new Set([
  "direct",
  "reject",
  "rejectdrop",
  "pass",
  "passrule",
  "compatible",
]);

const BUILTIN_NON_TESTABLE_NAMES = new Set([
  "DIRECT",
  "REJECT",
  "REJECT-DROP",
  "PASS",
  "COMPATIBLE",
]);

export type NodeHealthStatus = "healthy" | "unhealthy" | "untested";
export type LatencyTier = "fast" | "good" | "slow" | "bad" | "untested";

export function splitNodePrefix(raw: string): { source?: string; label: string } {
  return stripNodeSubPrefix(raw);
}

export function getNodeSourceKey(node: ProxyNodeItem): string | null {
  if (node.subscriptionId) return `sub:${node.subscriptionId}`;
  const parsed = splitNodePrefix(node.name);
  if (parsed.source) return `src:${parsed.source}`;
  return null;
}

export function getNodeSourceLabel(node: ProxyNodeItem): string | null {
  if (node.subscriptionName) return node.subscriptionName;
  const parsed = splitNodePrefix(node.name);
  return parsed.source || null;
}

export function isPhysicalNode(node: ProxyNodeItem): boolean {
  if (BUILTIN_NON_TESTABLE_NAMES.has(node.name.toUpperCase())) {
    return false;
  }
  return !META_NODE_TYPES.has(node.nodeType.toLowerCase());
}

export function isStrategyNode(nodeType: string): boolean {
  return META_NODE_TYPES.has(nodeType.toLowerCase());
}

export function isTestableNode(name: string, nodeType: string): boolean {
  if (BUILTIN_NON_TESTABLE_NAMES.has(name.toUpperCase())) {
    return false;
  }
  return !BUILTIN_NON_TESTABLE_TYPES.has(nodeType.toLowerCase());
}

export function getNodeHealthStatus(node: ProxyNodeItem): NodeHealthStatus {
  if (node.delay && node.delay > 0) return "healthy";
  if (node.alive === false) return "unhealthy";
  return "untested";
}

/**
 * Site-wide unified latency tiers:
 *   <= 120ms : fast (green / badge-success)
 *   <= 300ms : good (blue / badge-primary)
 *   <= 600ms : slow (amber / badge-warning)
 *   >  600ms or offline/timeout : bad (red / badge-error)
 *   untested : neutral
 */
export function delayToLatencyTier(
  delay?: number | null,
  alive = true
): LatencyTier {
  if (delay && delay > 0) {
    if (delay <= 120) return "fast";
    if (delay <= 300) return "good";
    if (delay <= 600) return "slow";
    return "bad";
  }
  if (!alive) return "bad";
  return "untested";
}

export function clusterLatencyTier(
  avgDelay: number | null,
  healthy: number,
  unhealthy: number
): LatencyTier {
  if (healthy > 0 && avgDelay !== null) {
    return delayToLatencyTier(avgDelay, true);
  }
  if (unhealthy > 0) return "bad";
  return "untested";
}

export function tierColor(tier: LatencyTier): string {
  switch (tier) {
    case "fast":
      return "#10b981";
    case "good":
      return "#3b82f6";
    case "slow":
      return "#f59e0b";
    case "bad":
      return "#ef4444";
    default:
      return "#94a3b8";
  }
}

export function delayBadgeClass(delay?: number | null, alive = true): string {
  switch (delayToLatencyTier(delay, alive)) {
    case "fast":
      return "badge badge-success";
    case "good":
      return "badge badge-primary";
    case "slow":
      return "badge badge-warning";
    case "bad":
      return "badge badge-error";
    default:
      return "badge badge-neutral";
  }
}

export interface UpdateProxyOption {
  value: string;
  label: string;
}

const IGNORED_UPDATE_GROUPS = new Set(["GLOBAL", "DIRECT", "REJECT", "广告拦截"]);

export function normalizeUpdateProxyValue(raw?: string | null): string {
  const t = raw?.trim() ?? "";
  if (!t) return "";
  return t.toUpperCase() === "DIRECT" ? "DIRECT" : t;
}

/** Counts unique physical nodes reachable inside a proxy group (direct nodes first, else nested). */
function countGroupPhysicalNodes(
  byName: Map<string, ProxiesOverview["groups"][number]>,
  groupName: string
): number {
  const root = byName.get(groupName);
  if (!root) return 0;
  const directNodes = new Set<string>();
  for (const n of root.nodes) {
    if (!n.name.trim()) continue;
    if (!byName.has(n.name) && isPhysicalNode(n)) {
      directNodes.add(n.name);
    }
  }
  if (directNodes.size > 0) return directNodes.size;

  const visited = new Set<string>();
  const nodes = new Set<string>();
  const queue = [groupName];
  while (queue.length > 0) {
    const cur = queue.shift()!;
    if (visited.has(cur)) continue;
    visited.add(cur);
    const grp = byName.get(cur);
    if (!grp) continue;
    for (const n of grp.nodes) {
      if (!n.name.trim()) continue;
      if (byName.has(n.name)) {
        if (!visited.has(n.name)) queue.push(n.name);
      } else if (isPhysicalNode(n)) {
        nodes.add(n.name);
      }
    }
  }
  return nodes.size;
}

export function isProxyGroupTarget(
  proxies: ProxiesOverview,
  target?: string | null
): boolean {
  const t = normalizeUpdateProxyValue(target);
  if (!t || t === "DIRECT" || t.startsWith("__Mio") || IGNORED_UPDATE_GROUPS.has(t)) {
    return false;
  }
  const byName = new Map(proxies.groups.map((g) => [g.name, g]));
  return byName.has(t) && countGroupPhysicalNodes(byName, t) > 0;
}

/**
 * Ensures a saved `updateProxy` value that isn't currently loaded (e.g. core stopped)
 * remains visible and selectable in the dropdown without silently falling back to Auto.
 */
export function withSavedUpdateProxyOption(
  baseOptions: UpdateProxyOption[],
  currentValue?: string | null
): UpdateProxyOption[] {
  const saved = normalizeUpdateProxyValue(currentValue);
  if (!saved || baseOptions.some((o) => o.value === saved)) {
    return baseOptions;
  }
  return [
    ...baseOptions.slice(0, 2),
    { value: saved, label: `[已配置] ${saved}` },
    ...baseOptions.slice(2),
  ];
}

/**
 * Builds SelectMenu options for choosing how a subscription should be fetched/updated:
 * Auto -> DIRECT -> Proxy Groups (sequential node polling) -> Individual Physical Nodes.
 */
export function buildSubscriptionUpdateProxyOptions(
  proxies: ProxiesOverview,
  currentValue?: string | null
): UpdateProxyOption[] {
  const opts: UpdateProxyOption[] = [
    { value: "", label: "自动（直连优先）" },
    { value: "DIRECT", label: "仅直连（DIRECT）" },
  ];
  const seen = new Set<string>(["", "DIRECT"]);
  const byName = new Map(proxies.groups.map((g) => [g.name, g]));

  for (const g of proxies.groups) {
    if (
      !g.name ||
      g.name.startsWith("__Mio") ||
      IGNORED_UPDATE_GROUPS.has(g.name) ||
      seen.has(g.name)
    ) {
      continue;
    }
    const count = countGroupPhysicalNodes(byName, g.name);
    if (count === 0) continue;
    seen.add(g.name);
    opts.push({
      value: g.name,
      label: `[代理组·轮询] ${g.name} (${count}节点)`,
    });
  }

  const nodeMap = new Map<string, ProxyNodeItem>();
  const rawNodes =
    proxies.allNodes && proxies.allNodes.length > 0
      ? proxies.allNodes
      : proxies.groups.flatMap((g) => g.nodes);
  for (const n of rawNodes) {
    if (!n.name.trim() || !isPhysicalNode(n)) continue;
    if (!nodeMap.has(n.name)) nodeMap.set(n.name, n);
  }
  const sortedNodes = Array.from(nodeMap.values()).sort((a, b) => {
    const da = a.delay && a.delay > 0 ? a.delay : 999999;
    const db = b.delay && b.delay > 0 ? b.delay : 999999;
    if (da !== db) return da - db;
    return a.name.localeCompare(b.name);
  });

  for (const n of sortedNodes) {
    if (seen.has(n.name)) continue;
    seen.add(n.name);
    const p = splitNodePrefix(n.name);
    const delayStr = n.delay && n.delay > 0 ? ` · ${n.delay}ms` : "";
    opts.push({
      value: n.name,
      label: `[节点] ${p.source ? `[${p.source}] ` : ""}${p.label}${delayStr}`,
    });
  }

  return withSavedUpdateProxyOption(opts, currentValue);
}
