import type { ProxiesOverview, SubscriptionChange } from "../types";
import { isPhysicalNode } from "../lib/proxyNodes";

export function subscriptionCounts(
  id: string,
  proxies: ProxiesOverview,
  running: boolean,
  single: boolean,
  testing: Set<string>,
  change?: SubscriptionChange,
) {
  let ok = 0,
    pending = 0,
    timeout = 0;
  const seen = new Set<string>();
  if (running) {
    for (const n of proxies.allNodes ?? []) {
      if (
        !isPhysicalNode(n) ||
        seen.has(n.name) ||
        n.subscriptionId === "__custom__" ||
        !(n.subscriptionId === id || (single && !n.subscriptionId))
      ) {
        continue;
      }
      seen.add(n.name);
      if (testing.has(n.name)) pending++;
      else if (n.delay && n.delay > 0) ok++;
      else if (!n.alive) timeout++;
      else pending++;
    }
  }
  const total = Math.max(seen.size, change?.total || proxies.providers[id] || 0);
  return { ok, pending, timeout, total, unloaded: total - seen.size };
}

export function SubscriptionSummary({
  id,
  proxies,
  change,
  running,
  single,
  testing,
}: {
  id: string;
  proxies: ProxiesOverview;
  change?: SubscriptionChange;
  running: boolean;
  single: boolean;
  testing: Set<string>;
}) {
  const counts = subscriptionCounts(id, proxies, running, single, testing, change);
  if (!counts.total && !change) return null;

  const tooltip = [
    counts.total
      ? `可用 ${counts.ok}/${counts.total} · 待测 ${counts.pending} · 超时 ${counts.timeout} · 未加载 ${counts.unloaded}`
      : null,
    change
      ? `最近同步：新增 ${change.added} · 删除 ${change.removed} · 变更 ${change.changed}`
      : null,
  ]
    .filter(Boolean)
    .join("\n");

  const statusText = counts.total
    ? counts.timeout > 0
      ? `可用 ${counts.ok}/${counts.total} · 超时 ${counts.timeout}`
      : `可用 ${counts.ok}/${counts.total}`
    : null;

  return (
    <div
      className="mono"
      title={tooltip}
      style={{
        fontSize: 11.5,
        color: "var(--text-sub)",
        display: "flex",
        alignItems: "center",
        gap: 8,
        flexWrap: "wrap",
      }}
    >
      {statusText && <span>{statusText}</span>}
      {change && (change.added > 0 || change.removed > 0 || change.changed > 0) && (
        <span style={{ color: "var(--primary)" }}>
          同步 +{change.added} / -{change.removed} / ~{change.changed}
        </span>
      )}
    </div>
  );
}
